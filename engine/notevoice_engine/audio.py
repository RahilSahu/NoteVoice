"""Audio primitives: WAV decode/encode, mono conversion, crossfades, ducking.

All processing is local and dependency-light (NumPy + the optional C++ core).
"""

from __future__ import annotations

import struct
from dataclasses import dataclass

import numpy as np

from . import native


@dataclass
class Audio:
    samples: np.ndarray  # float32, mono
    sample_rate: int

    @property
    def duration_ms(self) -> int:
        if self.sample_rate <= 0:
            return 0
        return int(round(len(self.samples) * 1000.0 / self.sample_rate))


def _parse_wav(data: bytes) -> Audio:
    if len(data) < 44 or data[0:4] != b"RIFF" or data[8:12] != b"WAVE":
        raise ValueError("not a RIFF/WAVE file")

    channels = 1
    sample_rate = 16000
    bits = 16
    fmt = 1
    payload = b""

    pos = 12
    while pos + 8 <= len(data):
        chunk_id = data[pos : pos + 4]
        size = struct.unpack_from("<I", data, pos + 4)[0]
        body = pos + 8
        if chunk_id == b"fmt " and body + 16 <= len(data):
            fmt, channels = struct.unpack_from("<HH", data, body)
            sample_rate = struct.unpack_from("<I", data, body + 4)[0]
            bits = struct.unpack_from("<H", data, body + 14)[0]
        elif chunk_id == b"data":
            payload = data[body : body + size]
        pos = body + size + (size % 2)

    if not payload:
        raise ValueError("wav file has no audio data")
    if channels < 1:
        raise ValueError("wav file has no channels")

    if fmt == 3 and bits == 32:
        samples = np.frombuffer(payload, dtype="<f4").astype(np.float32)
    elif bits == 16:
        samples = np.frombuffer(payload, dtype="<i2").astype(np.float32) / 32768.0
    elif bits == 24:
        raw = np.frombuffer(payload, dtype=np.uint8).reshape(-1, 3)
        ints = (
            raw[:, 0].astype(np.int32)
            | (raw[:, 1].astype(np.int32) << 8)
            | (raw[:, 2].astype(np.int32) << 16)
        )
        ints = np.where(ints & 0x800000, ints - 0x1000000, ints)
        samples = ints.astype(np.float32) / 8388608.0
    elif bits == 32:
        samples = np.frombuffer(payload, dtype="<i4").astype(np.float32) / 2147483648.0
    else:
        raise ValueError(f"unsupported wav bit depth: {bits}")

    if channels > 1:
        samples = samples.reshape(-1, channels).mean(axis=1)
    return Audio(samples=np.ascontiguousarray(samples, dtype=np.float32), sample_rate=sample_rate)


def read_wav(data: bytes) -> Audio:
    return _parse_wav(data)


def read_wav_file(path: str) -> Audio:
    with open(path, "rb") as handle:
        return _parse_wav(handle.read())


def concat_wav_files(paths: list[str], max_seconds_each: float = 30.0) -> Audio | None:
    """Joins several reference samples into one mono clip (multi-sample cloning).

    Engines that condition on a reference file then hear every sample, which is
    what makes multi-sample profiles useful: more timbre coverage, fewer
    artefacts on unusual phonemes.
    """
    pieces: list[np.ndarray] = []
    rate = 24000
    for path in paths:
        try:
            audio = read_wav_file(path)
        except (OSError, ValueError):
            continue
        resampled = resample(audio.samples, audio.sample_rate, rate)
        limit = int(rate * max_seconds_each)
        pieces.append(resampled[:limit])
    if not pieces:
        return None
    gap = np.zeros(int(rate * 0.15), dtype=np.float32)
    joined: list[np.ndarray] = []
    for piece in pieces:
        joined.append(piece)
        joined.append(gap)
    return Audio(samples=np.concatenate(joined[:-1]).astype(np.float32), sample_rate=rate)


def to_pcm16(samples: np.ndarray) -> bytes:
    clipped = np.clip(np.asarray(samples, dtype=np.float32), -1.0, 1.0)
    return (clipped * 32767.0).astype("<i2").tobytes()


def wav_bytes(samples: np.ndarray, sample_rate: int, *, float32: bool = False) -> bytes:
    """Encodes mono float samples into a canonical WAV."""
    data = np.ascontiguousarray(np.asarray(samples, dtype=np.float32).reshape(-1))
    if float32:
        payload = data.astype("<f4").tobytes()
        bits, fmt = 32, 3
    else:
        payload = to_pcm16(data)
        bits, fmt = 16, 1
    block_align = 2 if bits == 16 else 4
    header = b"RIFF"
    header += struct.pack("<I", 36 + len(payload))
    header += b"WAVEfmt "
    header += struct.pack("<IHHIIHH", 16, fmt, 1, int(sample_rate), int(sample_rate) * block_align, block_align, bits)
    header += b"data"
    header += struct.pack("<I", len(payload))
    return header + payload


def resample(samples: np.ndarray, in_rate: int, out_rate: int) -> np.ndarray:
    return native.resample(np.asarray(samples, dtype=np.float32), in_rate, out_rate)


def normalize(samples: np.ndarray, target_peak: float = 0.92) -> np.ndarray:
    data = np.asarray(samples, dtype=np.float32)
    peak = float(np.max(np.abs(data))) if data.size else 0.0
    if peak < 1e-6:
        return data
    return np.clip(data * (target_peak / peak), -1.0, 1.0).astype(np.float32)


def crossfade_concat(chunks: list[np.ndarray], sample_rate: int, crossfade_ms: int = 45) -> np.ndarray:
    """Joins synthesized chunks with an equal-power crossfade."""
    pieces = [np.asarray(chunk, dtype=np.float32) for chunk in chunks if chunk is not None and len(chunk)]
    if not pieces:
        return np.zeros(0, dtype=np.float32)
    if len(pieces) == 1:
        return pieces[0]

    fade = max(0, int(sample_rate * crossfade_ms / 1000))
    if fade == 0:
        return np.concatenate(pieces)

    out = pieces[0]
    for piece in pieces[1:]:
        fade_len = min(fade, len(out), len(piece))
        if fade_len <= 1:
            out = np.concatenate([out, piece])
            continue
        t = np.linspace(0.0, 1.0, fade_len, dtype=np.float32)
        fade_in = np.sin(t * np.pi / 2) ** 2
        fade_out = np.cos(t * np.pi / 2) ** 2
        head = out[:-fade_len]
        tail = out[-fade_len:] * fade_out + piece[:fade_len] * fade_in
        out = np.concatenate([head, tail, piece[fade_len:]])
    return out.astype(np.float32)


def duck_mix(mic: np.ndarray, system: np.ndarray, duck_db: float = -12.0, threshold_db: float = -35.0) -> np.ndarray:
    """Mixes microphone and system audio, ducking playback while the user speaks.

    Mirrors the C++ implementation; the native library is preferred when built.
    """
    mic = np.asarray(mic, dtype=np.float32)
    system = np.asarray(system, dtype=np.float32)
    length = max(len(mic), len(system))
    if length == 0:
        return np.zeros(0, dtype=np.float32)
    mic = np.pad(mic, (0, length - len(mic)))
    system = np.pad(system, (0, length - len(system)))

    mic_rms = float(np.sqrt(np.mean(mic**2) + 1e-12))
    mic_db = 20.0 * np.log10(mic_rms + 1e-9)
    gain = 10.0 ** (duck_db / 20.0) if mic_db > threshold_db else 1.0
    mixed = mic + system * gain
    return np.tanh(mixed * 1.05).astype(np.float32)


def regions_from_vad(samples: np.ndarray, sample_rate: int, threshold_db: float = -42.0,
                     min_speech_ms: int = 180, gap_ms: int = 320) -> list[tuple[int, int]]:
    """Energy VAD returning speech regions in milliseconds (NumPy fallback)."""
    data = np.asarray(samples, dtype=np.float32)
    if data.size == 0:
        return []
    frame = max(1, int(sample_rate * 0.02))
    frames = len(data) // frame
    if frames == 0:
        return []
    trimmed = data[: frames * frame].reshape(frames, frame)
    rms = np.sqrt(np.mean(trimmed**2, axis=1) + 1e-12)
    level_db = 20.0 * np.log10(rms + 1e-9)
    noise = float(np.percentile(level_db, 15))
    open_thr = max(threshold_db, noise + 8.0)
    active = level_db > open_thr

    min_frames = max(1, int(min_speech_ms / 20))
    gap_frames = max(1, int(gap_ms / 20))

    regions: list[list[int]] = []
    start: int | None = None
    silence = 0
    for index, flag in enumerate(active):
        if flag:
            if start is None:
                start = index
            silence = 0
        elif start is not None:
            silence += 1
            if silence >= gap_frames:
                end = index - silence + 1
                if end - start >= min_frames:
                    regions.append([start, end])
                start = None
                silence = 0
    if start is not None and frames - start >= min_frames:
        regions.append([start, frames])

    return [(int(a * 20), int(b * 20)) for a, b in regions]
