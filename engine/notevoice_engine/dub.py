"""Dubbing: re-voice a video or recording in another language, locally.

Pipeline (every step is a resumable job with progress):

1. **Analyse** — extract the audio (ffmpeg), transcribe it into timed lines
   split at natural pauses, and pick the clearest few seconds of the speaker
   as a cloning reference (only with the user's consent).
2. **Translate** — batches of 20 lines through the configured LLM with the
   surrounding lines as context, a character budget from each line's slot and
   a glossary; locked lines are never touched. Translations can also be
   pasted or imported from SRT/VTT.
3. **Generate** — voice every line whose text, voice or engine changed, then
   fit each take to its slot: trim edge silence and speed up by at most
   1.35x; lines that still overrun are flagged with a "Shorten" suggestion.
4. **Export** — mix the dub over the original (ducked, voice-over style) or
   on its own, with a peak limiter, and write MP4 (video stream copied
   untouched), WAV, MP3, SRT, VTT or TXT.

Nothing here downloads a model: a missing voice or LLM is reported with the
model to install. Projects live in ``<data_dir>/dubs/<id>/``.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

from .audio import Audio, read_wav_file, resample, wav_bytes
from .config import settings
from .providers import llm, stt, tts

MAX_SPEEDUP = 1.35
SAMPLE_RATE = 24000
LANGUAGES = {
    "en": "English", "hi": "Hindi", "es": "Spanish", "fr": "French", "de": "German", "it": "Italian",
    "pt": "Portuguese", "ja": "Japanese", "zh": "Chinese", "ko": "Korean", "ar": "Arabic", "ru": "Russian",
    "nl": "Dutch", "pl": "Polish", "tr": "Turkish", "ta": "Tamil", "te": "Telugu", "bn": "Bengali",
    "mr": "Marathi", "gu": "Gujarati", "kn": "Kannada", "ml": "Malayalam", "ur": "Urdu", "id": "Indonesian",
    "vi": "Vietnamese", "th": "Thai", "uk": "Ukrainian", "sv": "Swedish", "fi": "Finnish", "el": "Greek",
}
# Container metadata wants ISO 639-2 codes.
ISO639_2 = {
    "en": "eng", "hi": "hin", "es": "spa", "fr": "fra", "de": "deu", "it": "ita", "pt": "por", "ja": "jpn",
    "zh": "zho", "ko": "kor", "ar": "ara", "ru": "rus", "nl": "nld", "pl": "pol", "tr": "tur", "ta": "tam",
    "te": "tel", "bn": "ben", "mr": "mar", "gu": "guj", "kn": "kan", "ml": "mal", "ur": "urd", "id": "ind",
    "vi": "vie", "th": "tha", "uk": "ukr", "sv": "swe", "fi": "fin", "el": "ell",
}
_lock = threading.RLock()
_jobs: dict[str, dict] = {}
_executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="dub")


class DubError(ValueError):
    pass


# ------------------------------------------------------------------ helpers --

def root() -> Path:
    return settings.data_dir / "dubs"


def ffmpeg() -> str | None:
    explicit = os.environ.get("NOTEVOICE_FFMPEG", "").strip()
    if explicit and (Path(explicit).is_file() or shutil.which(explicit)):
        return explicit if Path(explicit).is_file() else shutil.which(explicit)
    folder = os.environ.get("NOTEVOICE_FFMPEG_DIR", "").strip()
    if folder:
        candidate = Path(folder) / ("ffmpeg.exe" if os.name == "nt" else "ffmpeg")
        if candidate.is_file():
            return str(candidate)
    return shutil.which("ffmpeg")


def _ff(args: list[str], timeout: int = 3600) -> subprocess.CompletedProcess:
    binary = ffmpeg()
    if not binary:
        raise DubError("dubbing needs ffmpeg on this host (install it or set NOTEVOICE_FFMPEG)")
    process = subprocess.run(  # noqa: S603 - fixed binary, argument list (no shell)
        [binary, "-hide_banner", "-nostdin", "-y", *args], capture_output=True, timeout=timeout
    )
    if process.returncode != 0:
        tail = process.stderr.decode("utf-8", "ignore").strip().splitlines()[-1:] or ["ffmpeg failed"]
        raise DubError(f"ffmpeg: {tail[0][:300]}")
    return process


def probe(path: Path) -> dict:
    binary = ffmpeg()
    if not binary:
        raise DubError("dubbing needs ffmpeg on this host (install it or set NOTEVOICE_FFMPEG)")
    process = subprocess.run([binary, "-hide_banner", "-i", str(path)], capture_output=True, timeout=60)  # noqa: S603
    text = process.stderr.decode("utf-8", "ignore")
    match = re.search(r"Duration:\s*(\d+):(\d+):(\d+(?:\.\d+)?)", text)
    if not match:
        raise DubError("could not read this file as audio or video")
    hours, minutes, seconds = int(match.group(1)), int(match.group(2)), float(match.group(3))
    has_video = bool(re.search(r"Stream #\S+.*Video:", text)) and "attached pic" not in text
    has_audio = bool(re.search(r"Stream #\S+.*Audio:", text))
    if not has_audio:
        raise DubError("the file has no audio track to dub")
    return {"duration_ms": int((hours * 3600 + minutes * 60 + seconds) * 1000), "has_video": has_video}


def _project_dir(project_id: str) -> Path:
    if not re.fullmatch(r"[0-9a-f]{12}", project_id or ""):
        raise DubError("invalid project id")
    return root() / project_id


def load(project_id: str) -> dict:
    path = _project_dir(project_id) / "project.json"
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as error:
        raise KeyError(project_id) from error


def save(project: dict) -> dict:
    project["updated_at"] = int(time.time())
    folder = _project_dir(project["id"])
    folder.mkdir(parents=True, exist_ok=True)
    tmp = folder / "project.json.tmp"
    tmp.write_text(json.dumps(project, indent=1, ensure_ascii=False), encoding="utf-8")
    tmp.replace(folder / "project.json")
    return project


def summary(project: dict) -> dict:
    lines = project.get("lines", [])
    return {
        "id": project["id"],
        "title": project["title"],
        "status": project.get("status", ""),
        "target_language": project["target_language"],
        "source_language": project.get("source_language", "auto"),
        "duration_ms": project["source"].get("duration_ms", 0),
        "has_video": project["source"].get("has_video", False),
        "lines": len(lines),
        "translated": sum(1 for line in lines if line.get("text")),
        "voiced": sum(1 for line in lines if line.get("take") and not _stale(project, line)),
        "needs_fix": sum(1 for line in lines if line.get("take") and not line["take"].get("fits", True)),
        "created_at": project["created_at"],
        "updated_at": project.get("updated_at", project["created_at"]),
    }


def list_projects() -> list[dict]:
    folder = root()
    items = []
    if folder.exists():
        for path in folder.glob("*/project.json"):
            try:
                items.append(summary(json.loads(path.read_text(encoding="utf-8"))))
            except (OSError, ValueError, KeyError):
                continue
    return sorted(items, key=lambda item: item["updated_at"], reverse=True)


# --------------------------------------------------------------------- jobs --

def _start(kind: str, project_id: str, work) -> dict:
    with _lock:
        for job in _jobs.values():
            if job["project_id"] == project_id and job["state"] in {"queued", "running"}:
                raise DubError(f"a {job['kind']} job is already running for this project")
        job = {
            "id": uuid.uuid4().hex[:12], "kind": kind, "project_id": project_id, "state": "queued",
            "progress": 0.0, "step": "", "error": "", "result": None, "started_at": time.time(),
        }
        _jobs[job["id"]] = job

    def run() -> None:
        job["state"] = "running"
        try:
            job["result"] = work(job)
            job["state"] = "done"
            job["progress"] = 1.0
        except Exception as error:  # surfaced to the UI, logged for operators
            job["state"] = "failed"
            job["error"] = str(error)[:500]
            try:
                with _lock:
                    project = load(project_id)
                    project["status"] = f"{kind} failed"
                    project["last_error"] = job["error"]
                    save(project)
            except (KeyError, OSError):
                pass

    _executor.submit(run)
    return job


def jobs(project_id: str = "") -> list[dict]:
    return [dict(job) for job in _jobs.values() if not project_id or job["project_id"] == project_id]


def get_job(job_id: str) -> dict | None:
    job = _jobs.get(job_id)
    return dict(job) if job else None


# ----------------------------------------------------------------- creating --

def create(source_path: str, title: str, target_language: str, *, source_language: str = "auto",
           voice_mode: str = "clone", engine: str = "", voice: str = "", mix: str = "voiceover",
           consent: bool = False, glossary: str = "", copy_source: bool = False) -> dict:
    source = Path(source_path).expanduser()
    if not source.is_file():
        raise DubError(f"source file not found: {source}")
    if target_language not in LANGUAGES:
        raise DubError(f"unsupported target language '{target_language}'")
    if voice_mode not in {"clone", "library"}:
        raise DubError("voice_mode must be 'clone' or 'library'")
    if voice_mode == "clone" and not consent:
        raise DubError("cloning the speaker's voice needs their consent — tick the consent box, or use a library voice")
    if mix not in {"voiceover", "replace"}:
        raise DubError("mix must be 'voiceover' or 'replace'")
    info = probe(source)
    project_id = uuid.uuid4().hex[:12]
    folder = _project_dir(project_id)
    folder.mkdir(parents=True, exist_ok=True)
    uploads = root() / "uploads"
    uploaded = uploads.resolve() in source.resolve().parents
    if copy_source or uploaded:
        stored = folder / f"source{source.suffix.lower()[:8]}"
        if uploaded:
            shutil.move(str(source), stored)  # uploads belong to the project from now on
        else:
            shutil.copy2(source, stored)
        source = stored
    project = {
        "id": project_id,
        "title": (title or source.stem)[:200],
        "created_at": int(time.time()),
        "source": {"path": str(source), **info},
        "source_language": source_language or "auto",
        "target_language": target_language,
        "voice": {"mode": voice_mode, "engine": engine, "voice": voice, "consent": bool(consent)},
        "mix": mix,
        "glossary": glossary[:2000],
        "lines": [],
        "status": "analysing",
        "exports": [],
    }
    save(project)
    job = _start("analyse", project_id, lambda job: _analyse(project_id, job))
    return {"project": project, "job": job}


def _analyse(project_id: str, job: dict) -> dict:
    project = load(project_id)
    folder = _project_dir(project_id)
    audio_path = folder / "audio.wav"
    job["step"] = "extracting audio"
    _ff(["-i", project["source"]["path"], "-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", str(audio_path)])
    job["progress"] = 0.15
    audio = read_wav_file(str(audio_path))
    job["step"] = "transcribing"
    result = stt.transcribe(audio, settings.default_stt_model, project.get("source_language", "auto"))
    job["progress"] = 0.75
    lines = build_lines([(s.start_ms, s.end_ms, s.text) for s in result.segments])
    project["lines"] = lines
    if project.get("source_language", "auto") in {"", "auto"}:
        project["detected_language"] = result.language
    project["stt_engine"] = result.engine or result.model
    if project["voice"]["mode"] == "clone":
        job["step"] = "choosing a voice reference"
        reference = pick_reference(audio, lines)
        if reference is not None:
            (folder / "speaker.wav").write_bytes(wav_bytes(reference, audio.sample_rate))
            project["voice"]["reference"] = "speaker.wav"
    project["status"] = "ready to translate" if lines else "no speech found"
    save(project)
    return summary(project)


def build_lines(segments: list[tuple[int, int, str]], max_ms: int = 9000, gap_ms: int = 350) -> list[dict]:
    """Merges recogniser segments into dubbing lines split at natural pauses."""
    lines: list[dict] = []
    for start, end, text in segments:
        text = (text or "").strip()
        if not text:
            continue
        if lines:
            last = lines[-1]
            joinable = (
                start - last["end_ms"] <= gap_ms
                and end - last["start_ms"] <= max_ms
                and not re.search(r"[.!?。！？]$", last["source_text"])
            )
            if joinable:
                last["end_ms"] = end
                last["source_text"] = f"{last['source_text']} {text}"
                continue
        lines.append({"start_ms": int(start), "end_ms": int(max(end, start + 400)), "source_text": text})
    for index, line in enumerate(lines):
        line.update({"id": f"l{index:04d}", "text": "", "locked": False, "take": None})
    return lines


def pick_reference(audio: Audio, lines: list[dict], target_ms: int = 9000) -> np.ndarray | None:
    """The clearest few seconds of speech: the loudest-but-unclipped long lines."""
    if not lines:
        return None
    rate = audio.sample_rate
    scored = []
    for line in lines:
        piece = audio.samples[int(line["start_ms"] * rate / 1000):int(line["end_ms"] * rate / 1000)]
        if piece.size < rate:  # shorter than 1 s
            continue
        rms = float(np.sqrt(np.mean(piece ** 2)) + 1e-9)
        clipped = float(np.mean(np.abs(piece) > 0.98))
        scored.append((rms * (1 - 10 * clipped) * min(1.0, piece.size / (rate * 4)), piece))
    if not scored:
        return None
    scored.sort(key=lambda item: item[0], reverse=True)
    chosen, total = [], 0
    for _, piece in scored:
        chosen.append(piece)
        total += int(piece.size * 1000 / rate)
        if total >= target_ms:
            break
    gap = np.zeros(int(rate * 0.25), dtype=np.float32)
    joined = np.concatenate([part for piece in chosen for part in (piece, gap)])
    return joined[: int(rate * 15)].astype(np.float32)


# --------------------------------------------------------------- translate --

def _budget(line: dict, source_text: str) -> int:
    seconds = max(0.5, (line["end_ms"] - line["start_ms"]) / 1000)
    return max(int(seconds * 15), int(len(source_text) * 1.1))


def translate(project_id: str, provider: str = "", creds: llm.Credentials | None = None) -> dict:
    load(project_id)
    return _start("translate", project_id, lambda job: _translate(project_id, job, provider, creds))


def _translate(project_id: str, job: dict, provider: str, creds) -> dict:
    project = load(project_id)
    target = LANGUAGES[project["target_language"]]
    todo = [line for line in project["lines"] if not line.get("locked")]
    for start in range(0, len(todo), 20):
        batch = todo[start:start + 20]
        job["step"] = f"translating lines {start + 1}–{start + len(batch)}"
        sources = [f"{line['source_text']} [max {_budget(line, line['source_text'])} chars]" for line in batch]
        translated = llm.translate(sources, target, provider=provider, creds=creds, glossary=project.get("glossary", ""))
        with _lock:
            fresh = load(project_id)
            by_id = {line["id"]: line for line in fresh["lines"]}
            for line, text in zip(batch, translated):
                current = by_id.get(line["id"])
                # A line the user edited or locked meanwhile keeps the user's text.
                if current and not current.get("locked") and current.get("text", "") == line.get("text", ""):
                    current["text"] = re.sub(r"\s*\[max \d+ chars\]\s*$", "", text).strip()
            fresh["status"] = "translated"
            save(fresh)
        job["progress"] = min(0.99, (start + len(batch)) / max(1, len(todo)))
    return summary(load(project_id))


def shorten(project_id: str, line_id: str, provider: str = "", creds=None) -> dict:
    project = load(project_id)
    line = next((item for item in project["lines"] if item["id"] == line_id), None)
    if line is None:
        raise KeyError(line_id)
    current = line.get("text") or line["source_text"]
    budget = max(8, int(len(current) * 0.75))
    target = LANGUAGES[project["target_language"]]
    prompt = (
        f"Shorten this {target} line to at most {budget} characters for dubbing. Keep the meaning, "
        f"names and numbers. Reply with the line only.\n\n{current}"
    )
    text, _ = llm.chat_messages([{"role": "user", "content": prompt}], provider or "auto", creds=creds, max_tokens=200)
    text = text.strip().splitlines()[0].strip() if text.strip() else current
    if len(text) >= len(current):
        raise DubError("the model could not find a shorter version")
    return {"line_id": line_id, "current": current, "suggestion": text}


def update_line(project_id: str, line_id: str, text: str | None = None, locked: bool | None = None) -> dict:
    with _lock:
        project = load(project_id)
        line = next((item for item in project["lines"] if item["id"] == line_id), None)
        if line is None:
            raise KeyError(line_id)
        if text is not None:
            line["text"] = text.strip()[:2000]
        if locked is not None:
            line["locked"] = bool(locked)
        save(project)
    return line


# Subtitle cues: "00:00:01,000 --> 00:00:02,500" (SRT) or with dots (VTT).
_CUE = re.compile(
    r"(\d{1,2}:)?(\d{1,2}):(\d{2})[.,](\d{3})\s*-->\s*(\d{1,2}:)?(\d{1,2}):(\d{2})[.,](\d{3})[^\n]*\n(.+?)(?:\n\s*\n|\Z)",
    re.S,
)


def _ms(h, m, s, f) -> int:
    return ((int(h[:-1]) if h else 0) * 3600 + int(m) * 60 + int(s)) * 1000 + int(f)


def paste(project_id: str, text: str, apply: bool = False) -> dict:
    """Assigns pasted translations to lines: SRT/VTT by overlap, else line by line."""
    project = load(project_id)
    lines = project["lines"]
    changes: list[dict] = []
    cues = [(_ms(*m.groups()[0:4]), _ms(*m.groups()[4:8]), " ".join(m.group(9).split())) for m in _CUE.finditer(text.replace("\r", ""))]
    if cues:
        for start, end, cue_text in cues:
            best, overlap = None, 0
            for line in lines:
                shared = min(end, line["end_ms"]) - max(start, line["start_ms"])
                if shared > overlap:
                    best, overlap = line, shared
            if best is not None:
                cue_text = re.sub(r"<[^>]+>", "", cue_text).strip()
                changes.append({"line_id": best["id"], "before": best.get("text", ""), "after": cue_text})
    else:
        rows = [re.sub(r"^\s*\d+[.)]\s*", "", row).strip() for row in text.splitlines() if row.strip()]
        for line, row in zip(lines, rows):
            changes.append({"line_id": line["id"], "before": line.get("text", ""), "after": row})
    merged: dict[str, dict] = {}
    for change in changes:
        if change["line_id"] in merged:
            merged[change["line_id"]]["after"] += " " + change["after"]
        else:
            merged[change["line_id"]] = change
    changes = [c for c in merged.values() if c["after"] != c["before"]]
    skipped = [c["line_id"] for c in changes if next(l for l in lines if l["id"] == c["line_id"]).get("locked")]
    if apply:
        with _lock:
            project = load(project_id)
            by_id = {line["id"]: line for line in project["lines"]}
            for change in changes:
                if change["line_id"] not in skipped:
                    by_id[change["line_id"]]["text"] = change["after"]
            save(project)
    return {"changes": changes, "skipped_locked": skipped, "applied": apply}


# ----------------------------------------------------------------- generate --

def _take_key(project: dict, line: dict) -> str:
    voice = project["voice"]
    raw = f"{line.get('text') or line['source_text']}|{voice.get('mode')}|{voice.get('engine')}|{voice.get('voice')}|{project['target_language']}"
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()[:16]


def _stale(project: dict, line: dict) -> bool:
    take = line.get("take")
    return not take or take.get("key") != _take_key(project, line)


def _engine_for(project: dict) -> tuple[object, str | None, str | None, str]:
    voice = project["voice"]
    folder = _project_dir(project["id"])
    reference = folder / voice.get("reference", "speaker.wav")
    if voice.get("mode") == "clone" and reference.exists():
        names = [voice.get("engine")] if voice.get("engine") else []
        names += ["qwen3-tts", "chatterbox", "omnivoice", "chatterbox-turbo", "luxtts"]
        for name in names:
            engine = tts.registry().get(name or "")
            if engine is not None and engine.supports_cloning and engine.availability()[0]:
                if project["target_language"] in engine.languages:
                    return engine, None, str(reference), ""
        warning = "no cloning engine for this language is installed; used a library voice instead"
    else:
        warning = ""
    engine, fallback = tts.resolve(voice.get("engine") or "")
    if engine is None or engine.name == "mock":
        for name in ("piper", "kokoro"):
            candidate = tts.registry()[name]
            if candidate.availability()[0] and project["target_language"] in candidate.languages:
                engine = candidate
                break
    if engine is None:
        raise DubError("no voice engine is installed — download Kokoro or a Piper voice in Models")
    if engine.name == "mock" and not settings.allow_mock:
        raise DubError("no voice engine is installed — download Kokoro or a Piper voice in Models")
    return engine, voice.get("voice") or None, None, warning or fallback


def trim_silence(samples: np.ndarray, rate: int, threshold: float = 0.01, pad_ms: int = 40) -> np.ndarray:
    if samples.size == 0:
        return samples
    loud = np.where(np.abs(samples) > threshold)[0]
    if loud.size == 0:
        return samples[:0]
    pad = int(rate * pad_ms / 1000)
    return samples[max(0, loud[0] - pad):min(samples.size, loud[-1] + pad)]


def time_stretch(samples: np.ndarray, rate: int, factor: float) -> np.ndarray:
    """Speeds speech up by ``factor`` without changing pitch (ffmpeg atempo)."""
    if abs(factor - 1.0) < 0.01:
        return samples
    with tempfile.TemporaryDirectory() as directory:
        source, target = Path(directory) / "in.wav", Path(directory) / "out.wav"
        source.write_bytes(wav_bytes(samples, rate))
        _ff(["-i", str(source), "-filter:a", f"atempo={factor:.4f}", "-ar", str(rate), str(target)], timeout=300)
        return read_wav_file(str(target)).samples


def generate(project_id: str, line_ids: list[str] | None = None, force: bool = False) -> dict:
    load(project_id)
    return _start("generate", project_id, lambda job: _generate(project_id, job, line_ids, force))


def _generate(project_id: str, job: dict, line_ids: list[str] | None, force: bool) -> dict:
    project = load(project_id)
    engine, voice, reference, warning = _engine_for(project)
    folder = _project_dir(project_id) / "takes"
    folder.mkdir(parents=True, exist_ok=True)
    lines = project["lines"]
    todo = [
        line for line in lines
        if (not line_ids or line["id"] in line_ids) and (force or _stale(project, line))
        and (line.get("text") or line["source_text"]).strip()
    ]
    for count, line in enumerate(todo, start=1):
        job["step"] = f"voicing line {count} of {len(todo)}"
        text = line.get("text") or line["source_text"]
        samples, rate = engine.synthesize(
            text, voice=voice, language=project["target_language"], sample_path=reference, seed=0
        )
        samples = resample(np.asarray(samples, dtype=np.float32), rate, SAMPLE_RATE)
        samples = trim_silence(samples, SAMPLE_RATE)
        index = lines.index(line)
        next_start = lines[index + 1]["start_ms"] if index + 1 < len(lines) else project["source"]["duration_ms"]
        slot_ms = max(line["end_ms"] - line["start_ms"], min(next_start, line["end_ms"] + 1200) - line["start_ms"])
        natural_ms = int(samples.size * 1000 / SAMPLE_RATE)
        speed = 1.0
        if natural_ms > slot_ms:
            speed = min(MAX_SPEEDUP, natural_ms / max(1, slot_ms))
            samples = time_stretch(samples, SAMPLE_RATE, speed)
        final_ms = int(samples.size * 1000 / SAMPLE_RATE)
        path = folder / f"{line['id']}.wav"
        path.write_bytes(wav_bytes(samples, SAMPLE_RATE))
        with _lock:
            fresh = load(project_id)
            for item in fresh["lines"]:
                if item["id"] == line["id"]:
                    item["take"] = {
                        "file": f"takes/{path.name}",
                        "duration_ms": final_ms,
                        "natural_ms": natural_ms,
                        "slot_ms": slot_ms,
                        "speed": round(speed, 3),
                        "fits": final_ms <= slot_ms + 120,
                        "engine": engine.name,
                        "key": _take_key(fresh, item),
                    }
            fresh["status"] = "voiced"
            if warning:
                fresh["last_warning"] = warning
            save(fresh)
        job["progress"] = count / max(1, len(todo))
    return summary(load(project_id))


# ------------------------------------------------------------------- export --

def mix(project: dict, keep_original: bool | None = None, skip_stale: bool = False) -> np.ndarray:
    folder = _project_dir(project["id"])
    total = int(project["source"]["duration_ms"] * SAMPLE_RATE / 1000) + SAMPLE_RATE
    dub = np.zeros(total, dtype=np.float32)
    speech = np.zeros(total, dtype=np.float32)
    for line in project["lines"]:
        take = line.get("take")
        if not take:
            continue
        if _stale(project, line):
            if skip_stale:
                continue
            raise DubError(f"line {line['id']} changed since it was voiced — generate it again or skip stale lines")
        samples = read_wav_file(str(folder / take["file"])).samples
        start = int(line["start_ms"] * SAMPLE_RATE / 1000)
        end = min(total, start + samples.size)
        dub[start:end] += samples[: end - start]
        speech[start:end] = 1.0
    under_original = (project.get("mix", "voiceover") == "voiceover") if keep_original is None else keep_original
    if under_original:
        original_audio = read_wav_file(str(folder / "audio.wav"))
        original = resample(original_audio.samples, original_audio.sample_rate, SAMPLE_RATE)[:total]
        original = np.pad(original, (0, max(0, total - original.size)))
        # Duck the original to -14 dB under the dub, with 150 ms ramps.
        ramp = int(SAMPLE_RATE * 0.15)
        kernel = np.ones(ramp, dtype=np.float32) / ramp
        envelope = np.clip(np.convolve(speech, kernel, mode="same"), 0, 1)
        gain = 1.0 - envelope * (1.0 - 10 ** (-14 / 20))
        dub = dub + original * gain
    peak = float(np.max(np.abs(dub))) if dub.size else 0.0
    if peak > 0.89:
        dub = np.tanh(dub / peak * 1.2) * 0.89  # soft limiter, ~-1 dBFS ceiling
    return dub.astype(np.float32)


def _cues(project: dict) -> list[tuple[int, int, str]]:
    return [(l["start_ms"], l["end_ms"], (l.get("text") or l["source_text"]).strip()) for l in project["lines"]]


def _stamp(ms: int, sep: str) -> str:
    return f"{ms // 3600000:02}:{ms // 60000 % 60:02}:{ms // 1000 % 60:02}{sep}{ms % 1000:03}"


def subtitles(project: dict, fmt: str) -> str:
    cues = _cues(project)
    if fmt == "srt":
        return "".join(f"{i}\n{_stamp(s, ',')} --> {_stamp(e, ',')}\n{t}\n\n" for i, (s, e, t) in enumerate(cues, 1))
    if fmt == "vtt":
        return "WEBVTT\n\n" + "".join(f"{_stamp(s, '.')} --> {_stamp(e, '.')}\n{t}\n\n" for s, e, t in cues)
    return "\n".join(t for _, _, t in cues) + "\n"


def export(project_id: str, fmt: str, keep_original_track: bool = False, skip_stale: bool = False) -> dict:
    if fmt not in {"mp4", "wav", "mp3", "srt", "vtt", "txt"}:
        raise DubError("format must be mp4, wav, mp3, srt, vtt or txt")
    project = load(project_id)
    if fmt == "mp4" and not project["source"].get("has_video"):
        raise DubError("the source has no video; export wav or mp3 instead")
    return _start("export", project_id, lambda job: _export(project_id, job, fmt, keep_original_track, skip_stale))


def _export(project_id: str, job: dict, fmt: str, keep_original_track: bool, skip_stale: bool) -> dict:
    project = load(project_id)
    folder = _project_dir(project_id) / "exports"
    folder.mkdir(parents=True, exist_ok=True)
    slug = re.sub(r"[^A-Za-z0-9_-]+", "-", project["title"]).strip("-")[:60] or "dub"
    name = f"{slug}.{project['target_language']}.{fmt}"
    target = folder / name
    if fmt in {"srt", "vtt", "txt"}:
        target.write_text(subtitles(project, fmt), encoding="utf-8")
    else:
        job["step"] = "mixing"
        mixed = mix(project, skip_stale=skip_stale)
        job["progress"] = 0.6
        mix_path = folder / "mix.wav"
        mix_path.write_bytes(wav_bytes(mixed, SAMPLE_RATE))
        if fmt == "wav":
            shutil.copy2(mix_path, target)
        elif fmt == "mp3":
            _ff(["-i", str(mix_path), "-c:a", "libmp3lame", "-q:a", "2", str(target)])
        else:
            job["step"] = "writing video"
            args = ["-i", project["source"]["path"], "-i", str(mix_path), "-map", "0:v:0", "-map", "1:a:0"]
            if keep_original_track:
                args += ["-map", "0:a:0"]
            args += ["-c:v", "copy", "-c:a", "aac", "-b:a", "160k",
                     "-metadata:s:a:0", f"language={ISO639_2.get(project['target_language'], 'und')}",
                     "-metadata:s:a:0", "title=NoteVoice dub", "-disposition:a:0", "default"]
            if keep_original_track:
                args += ["-disposition:a:1", "0"]
            _ff([*args, str(target)])
    with _lock:
        fresh = load(project_id)
        entry = {"name": name, "format": fmt, "bytes": target.stat().st_size, "at": int(time.time())}
        fresh["exports"] = [e for e in fresh.get("exports", []) if e["name"] != name] + [entry]
        fresh["status"] = "exported"
        save(fresh)
    return entry


def delete(project_id: str) -> bool:
    folder = _project_dir(project_id)
    if not folder.exists():
        return False
    with _lock:
        for job in _jobs.values():
            if job["project_id"] == project_id and job["state"] in {"queued", "running"}:
                raise DubError("wait for the running job to finish first")
        shutil.rmtree(folder)
    return True
