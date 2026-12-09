"""Speech-to-text engines: whisper.cpp, faster-whisper, Parakeet, offline demo.

All engines read weights from the models folder (installed by the model hub
or by hand) and never download on their own: a missing model is reported
with the exact fix instead of a surprise multi-GB fetch mid-meeting.
"""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import subprocess
import tempfile
import threading
from dataclasses import asdict, dataclass, field
from pathlib import Path

import numpy as np

from ..audio import Audio, regions_from_vad, resample, wav_bytes
from ..config import settings


@dataclass
class WordTiming:
    start_ms: int
    end_ms: int
    word: str


@dataclass
class TranscriptSegment:
    start_ms: int
    end_ms: int
    text: str
    speaker: str = ""
    words: list[WordTiming] = field(default_factory=list)


@dataclass
class Transcription:
    text: str
    language: str
    duration_ms: int
    model: str
    segments: list[TranscriptSegment] = field(default_factory=list)
    engine: str = ""

    def as_dict(self) -> dict:
        segments = []
        for segment in self.segments:
            item = asdict(segment)
            if not segment.words:
                item.pop("words", None)
            segments.append(item)
        return {
            "text": self.text,
            "language": self.language,
            "duration_ms": self.duration_ms,
            "model": self.model,
            "engine": self.engine,
            "segments": segments,
        }


def _module(name: str) -> bool:
    try:
        return importlib.util.find_spec(name) is not None
    except (ImportError, ValueError):
        return False


WHISPER_MODELS = [
    "whisper-tiny", "whisper-base", "whisper-small", "whisper-medium",
    "whisper-large", "whisper-turbo", "whisper-distil",
]

# Model name -> GGML file stems, best first.
_GGML_NAMES = {
    "whisper-tiny": ["tiny", "tiny.en", "tiny-q5_1", "tiny-q8_0", "tiny.en-q5_1"],
    "whisper-base": ["base.en", "base", "base-q5_1", "base.en-q5_1", "base-q8_0"],
    "whisper-small": ["small", "small.en", "small-q5_1", "small.en-q5_1", "small-q8_0"],
    "whisper-medium": ["medium", "medium.en", "medium-q5_0", "medium.en-q5_0", "medium-q8_0"],
    "whisper-large": ["large-v3", "large-v3-q5_0", "large-v2", "large-v2-q5_0"],
    "whisper-turbo": ["large-v3-turbo", "large-v3-turbo-q8_0", "large-v3-turbo-q5_0"],
}
_QUALITY = ["whisper-turbo", "whisper-large", "whisper-medium", "whisper-small", "whisper-base", "whisper-tiny"]
_CT2_DIRS = {
    "whisper-tiny": "tiny", "whisper-base": "base", "whisper-small": "small", "whisper-medium": "medium",
    "whisper-large": "large-v3", "whisper-turbo": "large-v3-turbo", "whisper-distil": "distil-large-v3",
}


def _threads() -> int:
    return max(1, int(os.environ.get("NOTEVOICE_STT_THREADS", "0") or 0) or (os.cpu_count() or 4))


class BaseSTT:
    name = "base"
    description = ""
    models: list[str] = WHISPER_MODELS

    def availability(self) -> tuple[bool, str]:
        return True, ""

    def installed_models(self) -> list[str]:
        return []

    def transcribe(self, audio: Audio, model: str, language: str, words: bool = False) -> Transcription:  # pragma: no cover
        raise NotImplementedError

    def unload(self) -> bool:
        return False

    def info(self) -> dict:
        available, reason = self.availability()
        return {
            "name": self.name,
            "kind": "stt",
            "description": self.description,
            "available": available,
            "reason": reason,
            "models": self.models,
            "installed": self.installed_models() if available else [],
        }


class WhisperCppSTT(BaseSTT):
    name = "whisper-cpp"
    description = "whisper.cpp GGML models (in-process via pywhispercpp, or the whisper-cli binary)"

    _cache: dict[str, object] = {}
    _lock = threading.Lock()

    def _dirs(self) -> list[Path]:
        return [settings.models_dir / "whisper.cpp", settings.models_dir]

    def _binary(self) -> str | None:
        binary = settings.whisper_cpp
        resolved = shutil.which(binary) if binary else None
        if not resolved and binary and Path(binary).exists():
            resolved = binary
        return resolved

    def _runtime(self) -> str:
        if _module("pywhispercpp"):
            return "pywhispercpp"
        return "binary" if self._binary() else ""

    def model_file(self, model: str) -> Path | None:
        for stem in _GGML_NAMES.get(model, [model.replace("whisper-", "")]):
            for folder in self._dirs():
                candidate = folder / f"ggml-{stem}.bin"
                if candidate.exists():
                    return candidate
        return None

    def best_file(self, model: str) -> tuple[str, Path] | None:
        exact = self.model_file(model)
        if exact:
            return model, exact
        for name in _QUALITY:
            path = self.model_file(name)
            if path:
                return name, path
        return None

    def installed_models(self) -> list[str]:
        return [name for name in _QUALITY if self.model_file(name)]

    def availability(self):
        if not self._runtime():
            return False, "install the runtime: pip install 'notevoice-engine[local]' (adds pywhispercpp)"
        if not self.installed_models():
            return False, "no Whisper model downloaded — install one in Settings → Models (from 32 MB)"
        return True, ""

    def transcribe(self, audio: Audio, model: str, language: str, words: bool = False) -> Transcription:
        chosen = self.best_file(model)
        if chosen is None:
            raise RuntimeError(f"no GGML model installed in {settings.models_dir}")
        used, model_file = chosen
        samples = np.clip(audio.samples, -1.0, 1.0).astype(np.float32)
        if audio.sample_rate != 16000:
            samples = resample(samples, audio.sample_rate, 16000)
        lang = "auto" if language in {"", "auto"} else language
        if ".en." in model_file.name or ".en-" in model_file.name:
            lang = "en"

        segments: list[TranscriptSegment] = []
        detected = lang
        if self._runtime() == "pywhispercpp":
            from pywhispercpp.model import Model  # type: ignore

            with self._lock:
                engine = self._cache.get(str(model_file))
                if engine is None:
                    self._cache.clear()
                    engine = Model(
                        str(model_file),
                        n_threads=_threads(),
                        redirect_whispercpp_logs_to=None,
                        print_progress=False,
                        print_realtime=False,
                    )
                    self._cache[str(model_file)] = engine
                pieces = engine.transcribe(  # type: ignore[attr-defined]
                    samples, language="" if lang == "auto" else lang, no_context=True
                )
            for piece in pieces:
                text = str(piece.text).strip()
                if text:
                    # pywhispercpp reports centiseconds.
                    segments.append(TranscriptSegment(int(piece.t0) * 10, int(piece.t1) * 10, text))
        else:
            with tempfile.TemporaryDirectory() as directory:
                wav_path = Path(directory) / "input.wav"
                wav_path.write_bytes(wav_bytes(samples, 16000))
                out_base = Path(directory) / "out"
                process = subprocess.run(
                    [settings.whisper_cpp, "-m", str(model_file), "-f", str(wav_path), "-oj",
                     "-of", str(out_base), "-l", lang, "-t", str(_threads())],
                    capture_output=True,
                    timeout=3600,
                )
                json_path = out_base.with_suffix(".json")
                if not json_path.exists():
                    raise RuntimeError(process.stderr.decode("utf-8", "ignore")[:400] or "whisper.cpp produced no output")
                payload = json.loads(json_path.read_text())
            detected = str(payload.get("result", {}).get("language", lang))
            for item in payload.get("transcription", []):
                offsets = item.get("offsets", {})
                start = int(offsets.get("from", 0))
                end = int(offsets.get("to", start + 800))
                text = str(item.get("text", "")).strip()
                if text:
                    segments.append(TranscriptSegment(start, end, text))

        text = " ".join(segment.text for segment in segments).strip()
        return Transcription(
            text=text,
            language=detected if detected not in {"", "auto"} else "auto",
            duration_ms=audio.duration_ms,
            model=used,
            segments=segments,
            engine=self.name,
        )

    def unload(self) -> bool:
        had = bool(self._cache)
        self._cache.clear()
        return had


class FasterWhisperSTT(BaseSTT):
    name = "faster-whisper"
    description = "CTranslate2 Whisper (int8 on CPU, float16 on CUDA) with VAD filtering and word timings"

    _models: dict[str, object] = {}
    _lock = threading.Lock()

    def _dir(self, model: str) -> Path | None:
        size = _CT2_DIRS.get(model, model.replace("whisper-", ""))
        path = settings.models_dir / "faster-whisper" / size
        return path if (path / "model.bin").exists() else None

    def installed_models(self) -> list[str]:
        return [name for name in [*_QUALITY, "whisper-distil"] if self._dir(name)]

    def availability(self):
        if not _module("faster_whisper"):
            return False, "install the runtime: pip install 'notevoice-engine[local]' (adds faster-whisper)"
        if not self.installed_models():
            return False, "no faster-whisper model downloaded — install one in Settings → Models"
        return True, ""

    def transcribe(self, audio: Audio, model: str, language: str, words: bool = False) -> Transcription:
        from faster_whisper import WhisperModel  # type: ignore

        used = model if self._dir(model) else next(iter(self.installed_models()), "")
        path = self._dir(used)
        if path is None:
            raise RuntimeError("no faster-whisper model installed")
        with self._lock:
            engine = self._models.get(str(path))
            if engine is None:
                self._models.clear()
                device, compute = "cpu", "int8"
                try:
                    import ctranslate2  # type: ignore

                    if ctranslate2.get_cuda_device_count() > 0:
                        device, compute = "cuda", "float16"
                except Exception:  # pragma: no cover - optional
                    pass
                engine = WhisperModel(str(path), device=device, compute_type=compute,
                                      cpu_threads=_threads(), local_files_only=True)
                self._models[str(path)] = engine
        samples = np.clip(audio.samples, -1.0, 1.0).astype(np.float32)
        if audio.sample_rate != 16000:
            samples = resample(samples, audio.sample_rate, 16000)
        pieces, info = engine.transcribe(  # type: ignore[union-attr]
            samples,
            language=None if language in {"", "auto"} else language,
            vad_filter=True,
            beam_size=5,
            word_timestamps=words,
            condition_on_previous_text=False,
        )
        segments: list[TranscriptSegment] = []
        for piece in pieces:
            timings = [
                WordTiming(int(word.start * 1000), int(word.end * 1000), word.word.strip())
                for word in (piece.words or [])
            ] if words else []
            segments.append(
                TranscriptSegment(int(piece.start * 1000), int(piece.end * 1000), piece.text.strip(), words=timings)
            )
        text = " ".join(segment.text for segment in segments).strip()
        return Transcription(
            text=text,
            language=getattr(info, "language", language) or language,
            duration_ms=audio.duration_ms,
            model=used,
            segments=segments,
            engine=self.name,
        )

    def unload(self) -> bool:
        had = bool(self._models)
        self._models.clear()
        return had


class ParakeetSTT(BaseSTT):
    """NVIDIA Parakeet TDT 0.6B v3 through the onnx-asr runtime.

    Long audio is split at pauses (energy VAD) into windows of at most ~25 s,
    each window is recognised on its own, and every window becomes a segment
    with real start/end times.
    """

    name = "parakeet"
    models = ["parakeet-tdt-0.6b-v3"]
    description = "NVIDIA Parakeet TDT 0.6B v3 (ONNX Runtime int8, 25 European languages, CPU friendly)"

    _model = None
    _lock = threading.Lock()

    def _model_dir(self) -> Path:
        return settings.models_dir / "parakeet-tdt-0.6b-v3"

    def installed_models(self) -> list[str]:
        return ["parakeet-tdt-0.6b-v3"] if any(self._model_dir().glob("encoder-model*.onnx")) else []

    def availability(self):
        if not _module("onnx_asr"):
            return False, "install the runtime: pip install 'notevoice-engine[local]' (adds onnx-asr)"
        if not self._model_dir().exists() or not self.installed_models():
            return False, "Parakeet is not downloaded — install it in Settings → Models (670 MB)"
        return True, ""

    def _load(self):
        import onnx_asr  # type: ignore

        with self._lock:
            if ParakeetSTT._model is None:
                quantization = "int8" if (self._model_dir() / "encoder-model.int8.onnx").exists() else None
                ParakeetSTT._model = onnx_asr.load_model(
                    "nemo-parakeet-tdt-0.6b-v3", path=str(self._model_dir()), quantization=quantization
                )
            return ParakeetSTT._model

    def transcribe(self, audio: Audio, model: str, language: str, words: bool = False) -> Transcription:
        engine = self._load()
        samples = np.clip(audio.samples, -1.0, 1.0).astype(np.float32)
        if audio.sample_rate != 16000:
            samples = resample(samples, audio.sample_rate, 16000)
        windows = _windows(samples, 16000, max_ms=25_000)
        segments: list[TranscriptSegment] = []
        for start_ms, end_ms in windows:
            piece = samples[int(start_ms * 16):int(end_ms * 16)]
            if piece.size < 1600:
                continue
            raw = engine.recognize(piece, sample_rate=16000)
            text = str(getattr(raw, "text", raw) or "").strip()
            if text:
                segments.append(TranscriptSegment(int(start_ms), int(end_ms), text))
        text = " ".join(segment.text for segment in segments).strip()
        return Transcription(
            text=text,
            language=language if language not in {"", "auto"} else "auto",
            duration_ms=audio.duration_ms,
            model="parakeet-tdt-0.6b-v3",
            segments=segments,
            engine=self.name,
        )

    def unload(self) -> bool:
        had = ParakeetSTT._model is not None
        ParakeetSTT._model = None
        return had


def _windows(samples: np.ndarray, rate: int, max_ms: int) -> list[tuple[int, int]]:
    """Speech regions merged into windows no longer than ``max_ms``."""
    regions = regions_from_vad(samples, rate) or [(0, int(len(samples) * 1000 / rate))]
    windows: list[tuple[int, int]] = []
    current_start, current_end = None, None
    for start, end in regions:
        start, end = int(start), int(end)
        while end - start > max_ms:
            if current_start is not None:
                windows.append((current_start, current_end))
                current_start = None
            windows.append((start, start + max_ms))
            start += max_ms
        if current_start is None:
            current_start, current_end = start, end
        elif end - current_start <= max_ms:
            current_end = end
        else:
            windows.append((current_start, current_end))
            current_start, current_end = start, end
    if current_start is not None:
        windows.append((current_start, current_end))
    padded = []
    total = int(len(samples) * 1000 / rate)
    for start, end in windows:
        padded.append((max(0, start - 150), min(total, end + 150)))
    return padded


class MockSTT(BaseSTT):
    name = "mock"
    description = "Offline demo transcriber (energy VAD + synthetic sentences); install a Whisper model for real text"

    LINES = [
        "Welcome everyone, thanks for joining the call today.",
        "Let us review where the privacy release stands right now.",
        "The local transcription pipeline is running on this machine.",
        "I will prepare the audit summary by Friday.",
        "We should confirm the retention policy before shipping.",
        "Any blockers for the deployment this week?",
        "The team agreed to keep all recordings on-premises.",
        "Next step is a security review with the platform group.",
    ]

    def installed_models(self) -> list[str]:
        return ["mock-demo"]

    def transcribe(self, audio: Audio, model: str, language: str, words: bool = False) -> Transcription:
        regions = regions_from_vad(audio.samples, audio.sample_rate)
        segments: list[TranscriptSegment] = []
        if not regions:
            regions = [(0, max(500, audio.duration_ms))]
        for index, (start, end) in enumerate(regions):
            line = self.LINES[index % len(self.LINES)]
            segments.append(TranscriptSegment(int(start), int(end), line))
        text = " ".join(segment.text for segment in segments)
        return Transcription(
            text=text,
            language=language if language not in {"", "auto"} else "en",
            duration_ms=audio.duration_ms,
            model="mock-demo",
            segments=segments,
            engine=self.name,
        )


_REGISTRY: dict[str, BaseSTT] | None = None


def registry() -> dict[str, BaseSTT]:
    global _REGISTRY
    if _REGISTRY is None:
        engines: list[BaseSTT] = [WhisperCppSTT(), FasterWhisperSTT(), ParakeetSTT(), MockSTT()]
        _REGISTRY = {engine.name: engine for engine in engines}
    return _REGISTRY


def catalog() -> list[dict]:
    return [engine.info() for engine in registry().values()]


def _order(model: str, prefer: str) -> list[BaseSTT]:
    engines = registry()
    ordered: list[BaseSTT] = []
    if prefer and prefer in engines:
        ordered.append(engines[prefer])
    if model.startswith("parakeet"):
        ordered.append(engines["parakeet"])
    if model == "whisper-distil":
        ordered.append(engines["faster-whisper"])
    ordered.extend([engines["whisper-cpp"], engines["faster-whisper"], engines["parakeet"], engines["mock"]])
    seen: set[str] = set()
    unique = []
    for engine in ordered:
        if engine.name not in seen:
            seen.add(engine.name)
            unique.append(engine)
    return unique


def ready() -> tuple[bool, str]:
    """Whether a real (non-demo) transcriber can run."""
    reasons = []
    for engine in registry().values():
        if engine.name == "mock":
            continue
        ok, reason = engine.availability()
        if ok:
            return True, ""
        reasons.append(reason)
    return False, reasons[0] if reasons else "no transcription engine"


def transcribe(audio: Audio, model: str, language: str = "auto", prefer: str = "", words: bool = False) -> Transcription:
    """Picks the best available engine, falling back to the demo engine."""
    last_error: Exception | None = None
    for engine in _order(model or settings.default_stt_model, prefer):
        if engine.name == "mock":
            continue
        available, _ = engine.availability()
        if not available:
            continue
        try:
            result = engine.transcribe(audio, model or settings.default_stt_model, language, words)
            if result.text.strip() or audio.duration_ms < 1500:
                return result
        except Exception as error:  # try the next engine
            last_error = error
            continue

    if last_error is not None and not settings.allow_mock:
        raise RuntimeError(f"all STT engines failed: {last_error}")
    if not settings.allow_mock:
        ok, reason = ready()
        raise RuntimeError(reason or "no transcription engine available")
    return registry()["mock"].transcribe(audio, model, language)


def unload_all() -> list[str]:
    return [engine.name for engine in registry().values() if engine.unload()]
