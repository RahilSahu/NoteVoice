"""ctypes bridge to the C++ audio core (`libnotevoice_audio`).

The C++ layer owns resampling, VAD, dual-stream ducking and WAV writing. When
the shared library is not built (for example a pure-Python install), the
NumPy fallbacks in :mod:`notevoice_engine.audio` take over, so the engine still
runs — it simply reports `native: false` in `/health`.
"""

from __future__ import annotations

import ctypes
import os
from pathlib import Path
from typing import Optional

import numpy as np

_LIB: Optional[ctypes.CDLL] = None
_LOAD_ERROR: Optional[str] = None


def _candidate_paths() -> list[Path]:
    override = os.environ.get("NOTEVOICE_NATIVE_LIB", "").strip()
    paths: list[Path] = []
    if override:
        paths.append(Path(override))
    here = Path(__file__).resolve()
    root = here.parent.parent.parent  # repository root
    paths.extend(
        [
            root / "native" / "build" / "libnotevoice_audio.so",
            root / "native" / "build" / "libnotevoice_audio.dylib",
            # CMake on Windows writes a DLL, and multi-config generators put it
            # in a per-configuration subdirectory.
            root / "native" / "build" / "notevoice_audio.dll",
            root / "native" / "build" / "Release" / "notevoice_audio.dll",
            root / "native" / "build" / "Debug" / "notevoice_audio.dll",
            Path("/usr/local/lib/libnotevoice_audio.so"),
            Path("/usr/lib/libnotevoice_audio.so"),
        ]
    )
    return paths


def _bind(lib: ctypes.CDLL) -> ctypes.CDLL:
    """Declares the C ABI signatures on a freshly loaded library."""
    lib.nv_resampler_new.restype = ctypes.c_void_p
    lib.nv_resampler_new.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_int]
    lib.nv_resampler_process.restype = ctypes.c_size_t
    lib.nv_resampler_process.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(ctypes.c_float),
        ctypes.c_size_t,
        ctypes.POINTER(ctypes.c_float),
        ctypes.c_size_t,
    ]
    lib.nv_resampler_free.argtypes = [ctypes.c_void_p]
    lib.nv_vad_new.restype = ctypes.c_void_p
    lib.nv_vad_new.argtypes = [ctypes.c_int, ctypes.c_float, ctypes.c_int]
    lib.nv_vad_push.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_float), ctypes.c_size_t]
    lib.nv_vad_push.restype = ctypes.c_int
    lib.nv_vad_free.argtypes = [ctypes.c_void_p]
    lib.nv_wav_write_f32.restype = ctypes.c_int
    lib.nv_wav_write_f32.argtypes = [
        ctypes.c_char_p,
        ctypes.POINTER(ctypes.c_float),
        ctypes.c_size_t,
        ctypes.c_int,
        ctypes.c_int,
    ]
    lib.nv_version.restype = ctypes.c_char_p
    return lib


def load() -> Optional[ctypes.CDLL]:
    global _LIB, _LOAD_ERROR
    if _LIB is not None:
        return _LIB
    for path in _candidate_paths():
        if not path.exists():
            continue
        try:
            _LIB = _bind(ctypes.CDLL(str(path)))
            return _LIB
        except (OSError, AttributeError) as error:  # pragma: no cover - environment dependent
            _LOAD_ERROR = str(error)
    # Last resort on Windows: let the loader search PATH for the DLL name.
    if os.name == "nt":  # pragma: no cover - environment dependent
        try:
            _LIB = _bind(ctypes.CDLL("notevoice_audio"))
            return _LIB
        except (OSError, AttributeError) as error:
            _LOAD_ERROR = str(error)
    if _LOAD_ERROR is None:
        _LOAD_ERROR = (
            "notevoice_audio library not found (build it with `make native` or "
            "`cmake --build native/build`, or set NOTEVOICE_NATIVE_LIB)"
        )
    return None


def available() -> bool:
    return load() is not None


def last_error() -> Optional[str]:
    return _LOAD_ERROR


def version() -> str:
    lib = load()
    if lib is None:
        return "unavailable"
    return (lib.nv_version() or b"unknown").decode("utf-8", "ignore")


def resample(samples: np.ndarray, in_rate: int, out_rate: int) -> np.ndarray:
    """Band-limited resampling through the C++ core, with a NumPy fallback."""
    data = np.ascontiguousarray(np.asarray(samples, dtype=np.float32).reshape(-1))
    if in_rate == out_rate or data.size == 0:
        return data
    lib = load()
    if lib is None:
        # Linear interpolation fallback.
        duration = data.size / float(in_rate)
        target = max(1, int(round(duration * out_rate)))
        src_positions = np.linspace(0.0, data.size - 1, num=data.size, dtype=np.float64)
        dst_positions = np.linspace(0.0, data.size - 1, num=target, dtype=np.float64)
        return np.interp(dst_positions, src_positions, data).astype(np.float32)

    handle = lib.nv_resampler_new(int(in_rate), int(out_rate), 1)
    if not handle:
        return data
    try:
        capacity = int(len(data) * out_rate / in_rate) + 64
        out = np.zeros(capacity, dtype=np.float32)
        written = lib.nv_resampler_process(
            handle,
            data.ctypes.data_as(ctypes.POINTER(ctypes.c_float)),
            data.size,
            out.ctypes.data_as(ctypes.POINTER(ctypes.c_float)),
            out.size,
        )
        return out[: int(written)]
    finally:
        lib.nv_resampler_free(handle)


def write_wav_f32(path: str | Path, samples: np.ndarray, sample_rate: int) -> bool:
    lib = load()
    data = np.ascontiguousarray(np.asarray(samples, dtype=np.float32).reshape(-1))
    if lib is None:
        return False
    written = lib.nv_wav_write_f32(
        str(path).encode("utf-8"),
        data.ctypes.data_as(ctypes.POINTER(ctypes.c_float)),
        data.size,
        1,
        int(sample_rate),
    )
    return bool(written)


class Vad:
    """Streaming VAD from the C++ core (no fallback: use `audio.vad_regions`)."""

    def __init__(self, sample_rate: int = 16000, threshold_db: float = -42.0, hangover_ms: int = 320):
        lib = load()
        if lib is None:
            raise RuntimeError(last_error() or "native library unavailable")
        self._lib = lib
        self._handle = lib.nv_vad_new(int(sample_rate), float(threshold_db), int(hangover_ms))
        if not self._handle:
            raise RuntimeError("could not create VAD")
        self._closed = False

    def push(self, samples: np.ndarray) -> bool:
        data = np.ascontiguousarray(np.asarray(samples, dtype=np.float32).reshape(-1))
        result = self._lib.nv_vad_push(
            self._handle, data.ctypes.data_as(ctypes.POINTER(ctypes.c_float)), data.size
        )
        return bool(result)

    def close(self) -> None:
        if not self._closed:
            self._lib.nv_vad_free(self._handle)
            self._closed = True

    def __del__(self) -> None:  # pragma: no cover - best effort
        try:
            self.close()
        except Exception:
            pass
