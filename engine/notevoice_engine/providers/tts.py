"""Text-to-speech engines.

Every engine is local and loads weights from the models folder the model hub
manages (or the operator filled by hand). Loaded models are cached, so only
the first request after start-up pays the load cost. Optional engines report
exactly why they are unavailable instead of failing at request time, and a
deterministic demo engine keeps the pipeline testable on a machine with no
weights at all.
"""

from __future__ import annotations

import hashlib
import importlib.util
import shutil
import subprocess
import tempfile
import threading
from dataclasses import dataclass
from pathlib import Path

import numpy as np

from ..audio import read_wav_file
from ..config import settings


@dataclass
class EngineInfo:
    name: str
    kind: str
    languages: list[str]
    description: str
    available: bool
    reason: str = ""
    voices: list[str] | None = None
    licence: str = ""
    commercial: bool | None = True
    supports_cloning: bool = False
    supports_instruct: bool = False
    supports_tags: bool = False


def _module(name: str) -> bool:
    try:
        return importlib.util.find_spec(name) is not None
    except (ImportError, ValueError):
        return False


def _models_dir() -> Path:
    return settings.models_dir


def _first_existing(*relatives: str) -> Path | None:
    for relative in relatives:
        path = _models_dir() / relative
        if path.exists():
            return path
    return None


class BaseTTS:
    name = "base"
    languages = ["en"]
    description = ""
    licence = "Apache-2.0"
    commercial: bool | None = True
    supports_cloning = False
    supports_instruct = False
    supports_tags = False
    _lock = threading.Lock()

    def availability(self) -> tuple[bool, str]:
        return True, ""

    def voices(self) -> list[str]:
        return []

    def synthesize(
        self,
        text: str,
        *,
        voice: str | None = None,
        language: str = "en",
        sample_path: str | None = None,
        seed: int = 0,
        speed: float = 1.0,
    ) -> tuple[np.ndarray, int]:  # pragma: no cover - interface
        raise NotImplementedError

    def unload(self) -> bool:
        cache = getattr(self, "_cache", None)
        if isinstance(cache, dict) and cache:
            cache.clear()
            return True
        return False

    def info(self) -> EngineInfo:
        available, reason = self.availability()
        voices = self.voices() if available else []
        return EngineInfo(
            self.name, "tts", self.languages, self.description, available, reason,
            voices=voices[:400], licence=self.licence, commercial=self.commercial,
            supports_cloning=self.supports_cloning, supports_instruct=self.supports_instruct,
            supports_tags=self.supports_tags,
        )


class MockTTS(BaseTTS):
    """Deterministic demo synthesiser (no model, no network, no licence)."""

    name = "mock"
    languages = ["en", "es", "fr", "de", "it", "pt", "hi", "ja", "zh", "ar", "sw"]
    description = "Deterministic offline placeholder used when no TTS weights are installed"
    licence = "MIT"

    def voices(self) -> list[str]:
        return ["demo"]

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        sr = 24000
        text = text or " "
        digest = hashlib.sha256(f"{seed}:{voice or ''}:{text}".encode("utf-8")).digest()
        base = 96.0 + (digest[0] / 255.0) * 120.0
        seconds = max(0.4, len(text) * 0.052 / max(0.5, min(2.0, speed or 1.0)))
        count = int(sr * seconds)
        t = np.arange(count, dtype=np.float32) / sr

        vibrato = 1.0 + 0.01 * np.sin(2 * np.pi * 5.2 * t)
        phase = 2 * np.pi * base * vibrato * t
        signal = (
            0.55 * np.sin(phase)
            + 0.22 * np.sin(2 * phase)
            + 0.12 * np.sin(3 * phase)
            + 0.05 * np.sin(5 * phase)
        )

        syllables = 4.1 + (digest[1] / 255.0) * 1.6
        envelope = 0.55 + 0.45 * np.abs(np.sin(np.pi * syllables * t))
        char_times = np.linspace(0, seconds, num=max(1, len(text)), endpoint=False)
        pause = np.zeros(count, dtype=np.float32)
        for index, char in enumerate(text):
            if char in ".,;:!?—":
                start = int(char_times[index] * sr)
                end = min(count, start + int(sr * 0.13))
                pause[start:end] = 0.75
        envelope *= 1.0 - pause

        rng = np.random.default_rng(int.from_bytes(digest[:4], "little"))
        noise = rng.normal(0.0, 0.0035, count).astype(np.float32)
        audio = (signal * envelope).astype(np.float32) + noise
        peak = float(np.max(np.abs(audio)))
        if peak > 0:
            audio = audio / peak * 0.65
        return audio.astype(np.float32), sr


# Kokoro v1.0 voice roster (54 voices), grouped by language prefix.
KOKORO_VOICES = [
    "af_alloy", "af_aoede", "af_bella", "af_heart", "af_jessica", "af_kore", "af_nicole", "af_nova",
    "af_river", "af_sarah", "af_sky", "am_adam", "am_echo", "am_eric", "am_fenrir", "am_liam",
    "am_michael", "am_onyx", "am_puck", "am_santa", "bf_alice", "bf_emma", "bf_isabella", "bf_lily",
    "bm_daniel", "bm_fable", "bm_george", "bm_lewis", "ef_dora", "em_alex", "em_santa", "ff_siwis",
    "hf_alpha", "hf_beta", "hm_omega", "hm_psi", "if_sara", "im_nicola", "jf_alpha", "jf_gongitsune",
    "jf_nezumi", "jf_tebukuro", "jm_kumo", "pf_dora", "pm_alex", "pm_santa", "zf_xiaobei",
    "zf_xiaoni", "zf_xiaoxiao", "zf_xiaoyi", "zm_yunjian", "zm_yunxi", "zm_yunxia", "zm_yunyang",
]
_KOKORO_DEFAULT = {"en": "af_heart", "es": "ef_dora", "fr": "ff_siwis", "hi": "hf_alpha", "it": "if_sara",
                   "pt": "pf_dora", "ja": "jf_alpha", "zh": "zf_xiaobei"}
_KOKORO_ONNX_LANG = {"a": "en-us", "b": "en-gb", "e": "es", "f": "fr-fr", "h": "hi", "i": "it",
                     "p": "pt-br", "j": "ja", "z": "cmn"}


class KokoroTTS(BaseTTS):
    name = "kokoro"
    languages = ["en", "es", "fr", "hi", "it", "pt", "ja", "zh"]
    description = "Kokoro 82M with 54 preset voices; natural speech, fast on CPU (ONNX)"
    licence = "Apache-2.0"

    _cache: dict[str, object] = {}
    _pipelines: dict[str, object] = {}

    def _onnx_files(self) -> tuple[Path, Path] | None:
        voices = _first_existing("kokoro/voices-v1.0.bin", "voices-v1.0.bin")
        model = _first_existing(
            "kokoro/kokoro-v1.0.onnx", "kokoro/kokoro-v1.0.fp16.onnx", "kokoro/kokoro-v1.0.int8.onnx",
            "kokoro-v1.0.onnx", "kokoro-v1.0.int8.onnx",
        )
        if voices and model:
            return model, voices
        return None

    def availability(self):
        if _module("kokoro_onnx"):
            if self._onnx_files():
                return True, ""
            return False, "Kokoro is not downloaded — install it in Settings → Models (120 MB)"
        if _module("kokoro"):
            return True, ""
        return False, "install the runtime: pip install 'notevoice-engine[local]' (adds kokoro-onnx)"

    def voices(self) -> list[str]:
        return list(KOKORO_VOICES)

    def _voice_for(self, voice: str | None, language: str) -> str:
        name = (voice or "").strip()
        if name in KOKORO_VOICES:
            return name
        return _KOKORO_DEFAULT.get(language, "af_heart")

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del sample_path, seed
        name = self._voice_for(voice, language)
        files = self._onnx_files() if _module("kokoro_onnx") else None
        if files:
            from kokoro_onnx import Kokoro  # type: ignore

            key = str(files[0])
            with self._lock:
                engine = self._cache.get(key)
                if engine is None:
                    self._cache.clear()
                    engine = Kokoro(str(files[0]), str(files[1]))
                    self._cache[key] = engine
            lang = _KOKORO_ONNX_LANG.get(name[0], "en-us")
            samples, rate = engine.create(text, voice=name, speed=float(speed or 1.0), lang=lang)  # type: ignore[attr-defined]
            return np.asarray(samples, dtype=np.float32).reshape(-1), int(rate)

        from kokoro import KPipeline  # type: ignore

        lang_code = name[0] if name[0] in _KOKORO_ONNX_LANG else "a"
        pipeline = self._pipelines.get(lang_code)
        if pipeline is None:
            pipeline = KPipeline(lang_code=lang_code)
            self._pipelines[lang_code] = pipeline
        pieces: list[np.ndarray] = []
        sample_rate = 24000
        for result in pipeline(text, voice=name, speed=float(speed or 1.0)):  # type: ignore[operator]
            audio = getattr(result, "audio", None)
            if audio is None:
                continue
            array = audio.detach().cpu().numpy() if hasattr(audio, "detach") else np.asarray(audio)
            pieces.append(np.asarray(array, dtype=np.float32).reshape(-1))
        if not pieces:
            raise RuntimeError("kokoro produced no audio")
        return np.concatenate(pieces), sample_rate

    def unload(self) -> bool:
        had = bool(self._cache or self._pipelines)
        self._cache.clear()
        self._pipelines.clear()
        return had


class PiperTTS(BaseTTS):
    name = "piper"
    languages = [
        "ar", "bg", "bn", "ca", "cs", "cy", "da", "de", "el", "en", "es", "et", "eu", "fa", "fi", "fr",
        "gu", "he", "hi", "hu", "hy", "id", "is", "it", "ja", "ka", "kk", "kn", "ko", "ku", "lb", "lt",
        "lv", "ml", "mr", "ne", "nl", "no", "pl", "pt", "ro", "ru", "si", "sk", "sl", "sq", "sr", "sv",
        "sw", "ta", "te", "th", "tr", "uk", "ur", "vi", "zh", "af",
    ]
    description = "Piper neural voices: 190 voices in 58 languages incl. Hindi, Tamil, Telugu, Bengali; fast on any CPU"
    licence = "MIT (voice datasets vary)"

    _cache: dict[str, object] = {}

    def _folder(self) -> Path:
        return _models_dir() / "piper"

    def installed(self) -> dict[str, Path]:
        voices: dict[str, Path] = {}
        if settings.piper_model:
            path = Path(settings.piper_model)
            if path.exists():
                voices[path.stem] = path
        for folder in (self._folder(), _models_dir()):
            if folder.exists():
                for path in sorted(folder.glob("*.onnx")):
                    if path.with_suffix(".onnx.json").exists() or folder == self._folder():
                        voices.setdefault(path.stem, path)
        return voices

    def _runtime(self) -> str:
        if _module("piper_tts"):
            return "piper_tts"
        if _module("piper"):
            return "piper"
        binary = shutil.which(settings.piper_bin) if settings.piper_bin else None
        return "binary" if binary else ""

    def availability(self):
        if not self._runtime():
            return False, "install the runtime: pip install 'notevoice-engine[local]' (adds piper-tts)"
        if not self.installed():
            return False, "no Piper voice downloaded — pick one in Settings → Models (60 MB each)"
        return True, ""

    def voices(self) -> list[str]:
        return sorted(self.installed())

    def pick(self, voice: str | None, language: str) -> tuple[str, Path]:
        installed = self.installed()
        if not installed:
            raise RuntimeError("no Piper voice installed")
        key, _, _speaker = (voice or "").partition(":")
        if key in installed:
            return key, installed[key]
        family = (language or "en").split("-")[0].split("_")[0].lower()
        for name, path in installed.items():
            if name.split("_")[0].lower() == family:
                return name, path
        name = next(iter(installed))
        return name, installed[name]

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del sample_path, seed
        key, model = self.pick(voice, language)
        speaker = None
        if voice and ":" in voice:
            try:
                speaker = int(voice.split(":", 1)[1])
            except ValueError:
                speaker = None
        runtime = self._runtime()
        if runtime in {"piper_tts", "piper"}:
            module = __import__(runtime)
            PiperVoice = module.PiperVoice  # noqa: N806
            with self._lock:
                engine = self._cache.get(str(model))
                if engine is None:
                    if len(self._cache) >= 4:
                        self._cache.pop(next(iter(self._cache)))
                    engine = PiperVoice.load(str(model))
                    self._cache[str(model)] = engine
            config = None
            try:
                SynthesisConfig = module.SynthesisConfig  # noqa: N806
                config = SynthesisConfig(speaker_id=speaker, length_scale=1.0 / max(0.5, min(2.0, speed or 1.0)))
            except AttributeError:
                config = None
            chunks = list(engine.synthesize(text, syn_config=config))  # type: ignore[attr-defined]
            if not chunks:
                raise RuntimeError("piper produced no audio")
            rate = int(getattr(chunks[0], "sample_rate", 22050))
            audio = np.concatenate([np.asarray(chunk.audio_float_array, dtype=np.float32) for chunk in chunks])
            return audio, rate

        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "out.wav"
            args = [settings.piper_bin, "--model", str(model), "--output_file", str(out)]
            if speaker is not None:
                args += ["--speaker", str(speaker)]
            process = subprocess.run(args, input=text.encode("utf-8"), capture_output=True, timeout=300)
            if process.returncode != 0 or not out.exists():
                raise RuntimeError(process.stderr.decode("utf-8", "ignore")[:400] or "piper failed")
            audio = read_wav_file(str(out))
        return audio.samples, audio.sample_rate


class _TorchModelCache:
    """Shared cache for the heavy PyTorch engines (one model resident at a time)."""

    _models: dict[str, object] = {}
    _lock = threading.Lock()

    @classmethod
    def get(cls, key: str, loader):
        with cls._lock:
            model = cls._models.get(key)
            if model is None:
                limit = max(1, int(getattr(settings, "max_loaded_tts", 1) or 1))
                while len(cls._models) >= limit:
                    cls._models.pop(next(iter(cls._models)))
                model = loader()
                cls._models[key] = model
            return model

    @classmethod
    def drop(cls, prefix: str) -> bool:
        with cls._lock:
            keys = [key for key in cls._models if key.startswith(prefix)]
            for key in keys:
                cls._models.pop(key, None)
            return bool(keys)


def _torch_device() -> str:
    try:
        import torch  # type: ignore

        if torch.cuda.is_available():
            return "cuda"
        if getattr(torch.backends, "mps", None) and torch.backends.mps.is_available():
            return "mps"
    except Exception:  # pragma: no cover - torch optional
        pass
    return "cpu"


def _model_source(folder: str, repo: str, *alternatives: str) -> str:
    """Local weights win; otherwise the repo id (which only works online with a HF cache)."""
    for candidate in (folder, *alternatives):
        local = _models_dir() / candidate
        if local.exists():
            return str(local)
    return repo


class ChatterboxTTS(BaseTTS):
    name = "chatterbox"
    languages = ["en", "ar", "da", "de", "el", "es", "fi", "fr", "he", "hi", "it", "ja", "ko", "ms",
                 "nl", "no", "pl", "pt", "ru", "sv", "sw", "tr", "zh"]
    description = "Resemble AI Chatterbox multilingual zero-shot cloning, 23 languages"
    licence = "MIT"
    supports_cloning = True

    def availability(self):
        if not _module("chatterbox"):
            return False, "install the runtime: pip install chatterbox-tts, then download Chatterbox in Models"
        return True, ""

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del voice, seed, speed
        local = _models_dir() / "chatterbox"
        device = _torch_device()

        def load():
            try:
                from chatterbox.mtl_tts import ChatterboxMultilingualTTS  # type: ignore

                if local.exists():
                    return ("mtl", ChatterboxMultilingualTTS.from_local(str(local), device))
                return ("mtl", ChatterboxMultilingualTTS.from_pretrained(device=device))
            except ImportError:
                from chatterbox.tts import ChatterboxTTS as Engine  # type: ignore

                if local.exists():
                    return ("en", Engine.from_local(str(local), device))
                return ("en", Engine.from_pretrained(device=device))

        kind, engine = _TorchModelCache.get(f"chatterbox:{local}", load)
        kwargs = {"audio_prompt_path": sample_path} if sample_path else {}
        if kind == "mtl":
            kwargs["language_id"] = language
        audio = engine.generate(text, **kwargs)
        array = audio.detach().cpu().numpy() if hasattr(audio, "detach") else np.asarray(audio)
        return np.asarray(array, dtype=np.float32).reshape(-1), int(getattr(engine, "sr", 24000))

    def unload(self) -> bool:
        return _TorchModelCache.drop("chatterbox:")


class ChatterboxTurboTTS(ChatterboxTTS):
    name = "chatterbox-turbo"
    languages = ["en"]
    description = "Chatterbox Turbo: fast English cloning with [laugh] [sigh] [gasp] tags"
    supports_tags = True

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del voice, language, seed, speed
        local = _models_dir() / "chatterbox-turbo"
        device = _torch_device()

        def load():
            from chatterbox.tts_turbo import ChatterboxTurboTTS  # type: ignore

            if local.exists():
                return ChatterboxTurboTTS.from_local(str(local), device)
            return ChatterboxTurboTTS.from_pretrained(device=device)

        engine = _TorchModelCache.get(f"chatterbox-turbo:{local}", load)
        kwargs = {"audio_prompt_path": sample_path} if sample_path else {}
        audio = engine.generate(text, **kwargs)
        array = audio.detach().cpu().numpy() if hasattr(audio, "detach") else np.asarray(audio)
        return np.asarray(array, dtype=np.float32).reshape(-1), int(getattr(engine, "sr", 24000))

    def unload(self) -> bool:
        return _TorchModelCache.drop("chatterbox-turbo:")


class Qwen3TTS(BaseTTS):
    name = "qwen3-tts"
    languages = ["en", "zh", "ja", "ko", "fr", "de", "es", "it", "pt", "ru"]
    description = "Qwen3-TTS 0.6B/1.7B multilingual cloning with delivery instructions"
    supports_cloning = True
    supports_instruct = True

    def availability(self):
        if not _module("qwen_tts"):
            return False, "install the Qwen3-TTS runtime (pip install 'qwen-tts>=0.1.1') and download it in Models"
        return True, ""

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del seed, speed
        from qwen_tts import Qwen3TTSModel  # type: ignore

        variant = (voice or "").split("|", 1)[0].strip()
        folder = "qwen3-tts-1.7b" if variant == "1.7B" else "qwen3-tts"
        source = _model_source(folder, "Qwen/Qwen3-TTS-12Hz-0.6B-Base", "qwen3-tts", "qwen3-tts-1.7b")
        model = _TorchModelCache.get(f"qwen3:{source}", lambda: Qwen3TTSModel.from_pretrained(source))
        kwargs: dict = {"text": text, "language": _QWEN_LANGUAGE_NAMES.get(language, "English")}
        if sample_path:
            kwargs["ref_audio"] = sample_path
        try:
            wavs, sample_rate = model.generate_voice_clone(**kwargs)  # type: ignore[attr-defined]
        except AttributeError:
            wavs = model.generate(text, ref_audio=sample_path)  # older runtime
            sample_rate = getattr(model, "sample_rate", 24000)
        array = np.asarray(wavs[0], dtype=np.float32).reshape(-1)
        return array, int(sample_rate or 24000)

    def unload(self) -> bool:
        return _TorchModelCache.drop("qwen3:")


# Qwen3-TTS checkpoints take full language names, not ISO codes.
_QWEN_LANGUAGE_NAMES = {
    "zh": "Chinese",
    "en": "English",
    "ja": "Japanese",
    "ko": "Korean",
    "de": "German",
    "fr": "French",
    "ru": "Russian",
    "pt": "Portuguese",
    "es": "Spanish",
    "it": "Italian",
}

# The 9 preset speakers of the Qwen3-TTS CustomVoice checkpoint (Voicebox roster).
QWEN_CUSTOM_VOICES = [
    "Vivian",
    "Serena",
    "Uncle_Fu",
    "Dylan",
    "Eric",
    "Ryan",
    "Aiden",
    "Ono_Anna",
    "Sohee",
]

QWEN_VOICE_DESIGN_DEFAULT = "A clear, neutral voice with natural pacing."


class QwenCustomVoiceTTS(BaseTTS):
    """Qwen3-TTS CustomVoice: preset speakers, no reference audio needed.

    A natural-language delivery instruction rides on ``voice`` after a ``|``:
    ``voice="Ryan|Speak in a warm, cheerful tone"``.
    """

    name = "qwen-customvoice"
    languages = ["zh", "en", "ja", "ko", "de", "fr", "ru", "pt", "es", "it"]
    description = (
        "Qwen3-TTS CustomVoice 1.7B/0.6B preset-voice model with 9 built-in "
        "voices and natural-language delivery instructions, no reference audio needed"
    )
    supports_instruct = True

    def availability(self):
        if not _module("qwen_tts"):
            return False, (
                "pip install 'qwen-tts>=0.1.1' and install the Qwen3-TTS CustomVoice "
                "weights in Models (Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice)"
            )
        return True, ""

    def voices(self) -> list[str]:
        return list(QWEN_CUSTOM_VOICES)

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del sample_path, seed, speed
        available, reason = self.availability()
        if not available:
            raise RuntimeError(f"{self.name} unavailable: {reason}")
        from qwen_tts import Qwen3TTSModel  # type: ignore

        speaker, _, instruct = (voice or "").partition("|")
        speaker = speaker.strip() or "Ryan"
        instruct = instruct.strip()
        source = _model_source("qwen-customvoice", "Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice", "qwen-customvoice-0.6b")
        model = _TorchModelCache.get(f"qwen-cv:{source}", lambda: Qwen3TTSModel.from_pretrained(source))
        kwargs: dict = {
            "text": text,
            "language": _QWEN_LANGUAGE_NAMES.get(language, "English"),
            "speaker": speaker,
        }
        if instruct:
            kwargs["instruct"] = instruct
        wavs, sample_rate = model.generate_custom_voice(**kwargs)
        array = np.asarray(wavs[0], dtype=np.float32).reshape(-1)
        return array, int(sample_rate or getattr(model, "sample_rate", 24000))

    def unload(self) -> bool:
        return _TorchModelCache.drop("qwen-cv:")


class QwenVoiceDesignTTS(BaseTTS):
    """Qwen3-TTS VoiceDesign: builds a voice from a text description (passed as ``voice``)."""

    name = "qwen-voicedesign"
    languages = ["zh", "en", "ja", "ko", "de", "fr", "ru", "pt", "es", "it"]
    description = (
        "Qwen3-TTS VoiceDesign 1.7B model that builds a voice from a "
        "natural-language description, no preset or reference sample needed"
    )
    supports_instruct = True

    def availability(self):
        if not _module("qwen_tts"):
            return False, (
                "pip install 'qwen-tts>=0.1.1' and install the Qwen3-TTS VoiceDesign "
                "weights in Models (Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign)"
            )
        return True, ""

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del sample_path, seed, speed
        available, reason = self.availability()
        if not available:
            raise RuntimeError(f"{self.name} unavailable: {reason}")
        from qwen_tts import Qwen3TTSModel  # type: ignore

        if not hasattr(Qwen3TTSModel, "generate_voice_design"):
            raise RuntimeError(
                "the installed qwen-tts is too old for VoiceDesign; "
                "upgrade with: pip install -U 'qwen-tts>=0.1.1'"
            )
        description = (voice or "").strip() or QWEN_VOICE_DESIGN_DEFAULT
        source = _model_source("qwen-voicedesign", "Qwen/Qwen3-TTS-12Hz-1.7B-VoiceDesign")
        model = _TorchModelCache.get(f"qwen-vd:{source}", lambda: Qwen3TTSModel.from_pretrained(source))
        wavs, sample_rate = model.generate_voice_design(
            text=text,
            instruct=description,
            language=_QWEN_LANGUAGE_NAMES.get(language, "English"),
        )
        array = np.asarray(wavs[0], dtype=np.float32).reshape(-1)
        return array, int(sample_rate or getattr(model, "sample_rate", 24000))

    def unload(self) -> bool:
        return _TorchModelCache.drop("qwen-vd:")


class OmniVoiceTTS(BaseTTS):
    """k2-fsa OmniVoice: zero-shot voice cloning from a reference clip (``sample_path``)."""

    name = "omnivoice"
    languages = [
        "zh", "en", "ja", "ko", "de", "fr", "ru", "pt", "es", "it",
        "he", "ar", "da", "el", "fi", "hi", "ms", "nl", "no", "pl",
        "sv", "sw", "tr",
    ]
    description = (
        "k2-fsa OmniVoice zero-shot voice cloning in 23 languages; "
        "NON-COMMERCIAL ONLY: the OmniVoice model weights are CC-BY-NC, "
        "so output must not be used commercially"
    )
    licence = "CC-BY-NC-4.0"
    commercial = False
    supports_cloning = True

    def availability(self):
        if not _module("omnivoice"):
            return False, (
                "pip install omnivoice and install the k2-fsa/OmniVoice weights "
                "in Models (weights are CC-BY-NC, non-commercial use only)"
            )
        return True, ""

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del voice, seed, speed
        available, reason = self.availability()
        if not available:
            raise RuntimeError(f"{self.name} unavailable: {reason}")
        from omnivoice import OmniVoice  # type: ignore

        source = _model_source("omnivoice", "k2-fsa/OmniVoice")
        model = _TorchModelCache.get(
            f"omnivoice:{source}", lambda: OmniVoice.from_pretrained(source, device_map=_torch_device())
        )
        kwargs: dict = {
            "text": text,
            "language": {"ar": "arb"}.get(language, language),
            "num_step": 32,
        }
        if sample_path:
            kwargs["voice_clone_prompt"] = model.create_voice_clone_prompt(
                ref_audio=str(sample_path),
                ref_text=None,
            )
        audios = model.generate(**kwargs)
        array = np.asarray(audios[0], dtype=np.float32).reshape(-1)
        return array, int(getattr(model, "sampling_rate", 24000) or 24000)

    def unload(self) -> bool:
        return _TorchModelCache.drop("omnivoice:")


class TadaTTS(BaseTTS):
    name = "tada"
    languages = ["en", "fr", "de", "es", "it", "pt", "ja", "ko", "zh", "hi"]
    description = "HumeAI TADA speech-language model, long-form coherent audio"
    licence = "Llama-3.2"

    def availability(self):
        if not _module("tada"):
            return False, "install the TADA runtime and download TADA in Models"
        return True, ""

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del voice, language, sample_path, seed, speed
        import tada  # type: ignore

        source = str(_models_dir() / "tada")
        model = _TorchModelCache.get(f"tada:{source}", lambda: tada.load(source))
        audio = model.synthesize(text)
        return np.asarray(audio, dtype=np.float32).reshape(-1), 24000

    def unload(self) -> bool:
        return _TorchModelCache.drop("tada:")


class LuxTTS(BaseTTS):
    name = "luxtts"
    languages = ["en"]
    description = "Lightweight ~1GB VRAM engine, 48kHz output, 150x realtime on CPU"
    supports_cloning = True

    def availability(self):
        if not settings.luxtts_bin:
            return False, "set NOTEVOICE_LUXTTS_BIN to the luxtts binary"
        if not shutil.which(settings.luxtts_bin) and not Path(settings.luxtts_bin).exists():
            return False, f"luxtts binary not found: {settings.luxtts_bin}"
        return True, ""

    def synthesize(self, text, *, voice=None, language="en", sample_path=None, seed=0, speed=1.0):
        del voice, language, seed, speed
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "out.wav"
            args = [settings.luxtts_bin, "--text", text, "--out", str(out)]
            weights = _models_dir() / "luxtts"
            if weights.exists():
                args += ["--model-dir", str(weights)]
            if sample_path:
                args += ["--ref", str(sample_path)]
            process = subprocess.run(args, capture_output=True, timeout=600)
            if process.returncode != 0 or not out.exists():
                raise RuntimeError(process.stderr.decode("utf-8", "ignore")[:400] or "luxtts failed")
            audio = read_wav_file(str(out))
        return audio.samples, audio.sample_rate


_REGISTRY: dict[str, BaseTTS] | None = None


def registry() -> dict[str, BaseTTS]:
    global _REGISTRY
    if _REGISTRY is None:
        engines: list[BaseTTS] = [
            KokoroTTS(),
            PiperTTS(),
            ChatterboxTTS(),
            ChatterboxTurboTTS(),
            Qwen3TTS(),
            QwenCustomVoiceTTS(),
            QwenVoiceDesignTTS(),
            OmniVoiceTTS(),
            TadaTTS(),
            LuxTTS(),
            MockTTS(),
        ]
        _REGISTRY = {engine.name: engine for engine in engines}
    return _REGISTRY


def catalog() -> list[dict]:
    return [engine.info().__dict__ for engine in registry().values()]


# Real engines to try, in order, when the requested one cannot run. Cloning
# engines are not substitutes for each other's voices, so only engines that
# speak with a preset voice are used as a fallback.
_FALLBACK_ORDER = ["kokoro", "piper", "qwen-customvoice"]


def resolve(name: str) -> tuple[BaseTTS | None, str]:
    """Returns the engine to use and a warning string when a fallback is used."""
    engines = registry()
    engine = engines.get(name) or engines.get(settings.default_tts_engine)
    if engine is None:
        return None, f"unknown TTS engine '{name}'"
    available, reason = engine.availability()
    if available:
        return engine, ""
    for fallback in _FALLBACK_ORDER:
        candidate = engines.get(fallback)
        if candidate is None or candidate is engine:
            continue
        ok, _ = candidate.availability()
        if ok:
            return candidate, f"{engine.name} unavailable ({reason}); used {candidate.name} instead"
    if settings.allow_mock:
        return engines["mock"], f"{engine.name} unavailable ({reason}); used the offline demo engine"
    return None, f"{engine.name} unavailable: {reason}"


def presets() -> dict[str, list[str]]:
    piper = registry()["piper"]
    return {
        "kokoro": list(KOKORO_VOICES),
        "piper": piper.voices() or ["<download a Piper voice in Models>"],
        "qwen3-tts": ["clone:<reference sample>"],
        "qwen-customvoice": QWEN_CUSTOM_VOICES,
        "qwen-voicedesign": ["<natural-language voice description>"],
        "omnivoice": ["clone:<reference sample>"],
        "chatterbox": ["default", "clone:<reference sample>"],
        "chatterbox-turbo": ["default", "clone:<reference sample>"],
        "mock": ["demo"],
    }


def unload_all() -> list[str]:
    return [engine.name for engine in registry().values() if engine.unload()]


def warmup() -> None:
    """Optionally preloads the default engine (best effort)."""
    engine, _ = resolve(settings.default_tts_engine)
    if engine is None or engine.name == "mock":
        return
    try:
        engine.synthesize("warm up", language="en")
    except Exception:  # pragma: no cover - warmup is best effort
        pass
