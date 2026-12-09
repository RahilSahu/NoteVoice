"""Engine configuration, entirely environment driven.

The engine binds to loopback by default. It is meant to be reachable only by
the gateway process (same host or the same private Docker network).
"""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from pathlib import Path


def _env(name: str, default: str) -> str:
    return os.environ.get(name, default).strip()


def _env_float(name: str, default: float) -> float:
    try:
        return float(_env(name, str(default)))
    except ValueError:
        return default


def _env_int(name: str, default: int) -> int:
    try:
        return int(_env(name, str(default)))
    except ValueError:
        return default


def _env_bool(name: str, default: bool) -> bool:
    return _env(name, "1" if default else "0").lower() in {"1", "true", "yes", "on"}


def _default_models_dir() -> Path:
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    base = Path(xdg) if xdg else Path.home() / ".local" / "share"
    return base / "notevoice" / "models"


@dataclass
class EngineSettings:
    host: str = field(default_factory=lambda: _env("NOTEVOICE_ENGINE_HOST", "127.0.0.1"))
    port: int = field(default_factory=lambda: _env_int("NOTEVOICE_ENGINE_PORT", 17494))
    token: str = field(default_factory=lambda: _env("NOTEVOICE_ENGINE_TOKEN", ""))
    models_dir: Path = field(default_factory=lambda: Path(_env("NOTEVOICE_MODELS_DIR", str(_default_models_dir()))))
    data_dir: Path = field(
        default_factory=lambda: Path(_env("NOTEVOICE_DATA_DIR", str(Path.home() / ".local/share/notevoice")))
    )
    default_tts_engine: str = field(default_factory=lambda: _env("NOTEVOICE_TTS_ENGINE", "kokoro"))
    default_stt_model: str = field(default_factory=lambda: _env("NOTEVOICE_STT_MODEL", "whisper-base"))
    output_sample_rate: int = field(default_factory=lambda: _env_int("NOTEVOICE_OUTPUT_SAMPLE_RATE", 24000))
    # When real model weights/binaries are missing, the deterministic mock
    # engines keep the pipeline usable (tests, demos, air-gapped installs).
    allow_mock: bool = field(default_factory=lambda: _env_bool("NOTEVOICE_ALLOW_MOCK", True))
    crossfade_ms: int = field(default_factory=lambda: _env_int("NOTEVOICE_CROSSFADE_MS", 45))
    max_chars: int = field(default_factory=lambda: _env_int("NOTEVOICE_MAX_CHARS", 50000))
    # Largest accepted upload (audio, reference clips). The gateway enforces its
    # own limit as well; this one protects the engine when it is called directly.
    max_upload_mb: int = field(default_factory=lambda: _env_int("NOTEVOICE_MAX_UPLOAD_MB", 512))
    # Heavy inference jobs (TTS, transcription, summaries, chat, downloads) run
    # at most this many at once; extra callers get 503 instead of oversubscribing
    # the CPU/GPU. Live caption chunks are deliberately not counted.
    max_concurrency: int = field(
        default_factory=lambda: max(1, _env_int("NOTEVOICE_MAX_CONCURRENCY", 2))
    )
    # Summary/refine providers
    summary_provider: str = field(default_factory=lambda: _env("NOTEVOICE_SUMMARY_PROVIDER", "local"))
    ollama_url: str = field(default_factory=lambda: _env("NOTEVOICE_OLLAMA_URL", "http://127.0.0.1:11434"))
    ollama_model: str = field(default_factory=lambda: _env("NOTEVOICE_OLLAMA_MODEL", "qwen2.5:3b"))
    openai_base_url: str = field(
        default_factory=lambda: _env("NOTEVOICE_OPENAI_BASE_URL", "http://127.0.0.1:8000/v1")
    )
    openai_api_key: str = field(default_factory=lambda: _env("NOTEVOICE_OPENAI_API_KEY", "local"))
    openai_model: str = field(default_factory=lambda: _env("NOTEVOICE_OPENAI_MODEL", "local-model"))
    # Binary locations for optional engines.
    whisper_cpp: str = field(default_factory=lambda: _env("NOTEVOICE_WHISPER_CPP", "whisper-cli"))
    piper_bin: str = field(default_factory=lambda: _env("NOTEVOICE_PIPER_BIN", "piper"))
    piper_model: str = field(default_factory=lambda: _env("NOTEVOICE_PIPER_MODEL", ""))
    luxtts_bin: str = field(default_factory=lambda: _env("NOTEVOICE_LUXTTS_BIN", ""))
    native_lib: str = field(default_factory=lambda: _env("NOTEVOICE_NATIVE_LIB", ""))


settings = EngineSettings()
