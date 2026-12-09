"""Incremental (streaming) speech recognition.

The engine receives audio in short chunks — from the browser's MediaRecorder or
from the C++ capture helper — keeps a rolling window and emits *partial*
hypotheses with absolute timestamps while the speaker is still talking. On
`finish()` it decodes the remaining tail and returns the final transcript.

Everything happens on the local model; partials are best-effort and are
replaced by the final result, exactly like the upstream tools behave.
"""

from __future__ import annotations

import time
from dataclasses import dataclass, field

import numpy as np

from .audio import Audio, resample
from .providers import stt


@dataclass
class StreamingConfig:
    model: str = ""
    language: str = "auto"
    sample_rate: int = 16000
    window_ms: int = 8000
    hop_ms: int = 900
    min_window_ms: int = 500
    max_buffer_ms: int = 90_000


@dataclass
class StreamingSession:
    """Stateful decoder for one live stream.

    A session is created per recording. It is not thread safe: the HTTP and
    WebSocket routes serialise access with a lock.
    """

    config: StreamingConfig = field(default_factory=StreamingConfig)
    buffer: np.ndarray = field(default_factory=lambda: np.zeros(0, dtype=np.float32))
    buffer_start_ms: int = 0
    committed_ms: int = 0
    received_ms: int = 0
    last_decode_ms: int = 0
    segments: list[dict] = field(default_factory=list)
    partial: str = ""
    finished: bool = False
    created_at: float = field(default_factory=time.time)

    # ------------------------------------------------------------------ input
    def push(self, samples: np.ndarray, sample_rate: int) -> dict:
        """Adds audio and returns the current partial result."""
        data = np.asarray(samples, dtype=np.float32).reshape(-1)
        if sample_rate != self.config.sample_rate:
            data = resample(data, sample_rate, self.config.sample_rate)
        if data.size:
            self.buffer = np.concatenate([self.buffer, data])
            self.received_ms = self.buffer_start_ms + _ms(len(self.buffer), self.config.sample_rate)
        self._trim()
        if self.received_ms - self.last_decode_ms >= self.config.hop_ms:
            self._decode(final=False)
        return self.snapshot()

    def push_wav(self, payload: bytes) -> dict:
        audio = Audio(samples=np.zeros(0, dtype=np.float32), sample_rate=self.config.sample_rate)
        parsed = stt_audio_from_wav(payload)
        if parsed is not None:
            audio = parsed
        return self.push(audio.samples, audio.sample_rate)

    def finish(self) -> dict:
        self._decode(final=True)
        self.partial = " ".join(segment["text"] for segment in self.segments).strip()
        self.finished = True
        return self.snapshot()

    # ---------------------------------------------------------------- decoding
    def _trim(self) -> None:
        max_samples = int(self.config.max_buffer_ms * self.config.sample_rate / 1000)
        if len(self.buffer) > max_samples:
            drop = len(self.buffer) - max_samples
            self.buffer = self.buffer[drop:]
            self.buffer_start_ms += _ms(drop, self.config.sample_rate)

    def _decode(self, final: bool) -> None:
        if not len(self.buffer):
            return
        window_ms = max(self.config.min_window_ms, self.config.window_ms)
        if final:
            window_samples = len(self.buffer)
        else:
            window_samples = min(len(self.buffer), int(window_ms * self.config.sample_rate / 1000))
            if window_samples < int(self.config.min_window_ms * self.config.sample_rate / 1000):
                return
        start_sample = len(self.buffer) - window_samples
        window = self.buffer[start_sample:]
        window_start_ms = self.buffer_start_ms + _ms(start_sample, self.config.sample_rate)

        audio = Audio(samples=window, sample_rate=self.config.sample_rate)
        try:
            result = stt.transcribe(audio, self.config.model, self.config.language)
        except Exception:  # a partial never breaks the live stream
            self.last_decode_ms = self.received_ms
            return

        for segment in result.segments:
            start = window_start_ms + int(segment.start_ms)
            end = window_start_ms + int(segment.end_ms)
            text = (segment.text or "").strip()
            if not text or end <= self.committed_ms:
                continue
            if self.segments and self.segments[-1]["text"] == text and start < self.committed_ms:
                continue
            self.segments.append(
                {
                    "start_ms": max(start, self.committed_ms),
                    "end_ms": max(end, start + 1),
                    "text": text,
                    "speaker": segment.speaker or "",
                    "final": final,
                }
            )
            self.committed_ms = max(self.committed_ms, end)

        self.partial = " ".join(segment["text"] for segment in self.segments).strip()
        self.last_decode_ms = self.received_ms

    # ----------------------------------------------------------------- output
    def snapshot(self) -> dict:
        return {
            "text": self.partial,
            "partial": self.partial,
            "final": self.finished,
            "duration_ms": self.received_ms,
            "model": self.config.model,
            "language": self.config.language,
            "segments": self.segments,
        }

    def final_snapshot(self) -> dict:
        data = self.snapshot()
        data["final"] = True
        return data

    def final_snapshot(self) -> dict:
        data = self.snapshot()
        data["final"] = True
        return data

    @property
    def idle_seconds(self) -> float:
        return time.time() - self.created_at


def _ms(samples: int, sample_rate: int) -> int:
    if sample_rate <= 0:
        return 0
    return int(round(samples * 1000.0 / sample_rate))


def stt_audio_from_wav(payload: bytes) -> Audio | None:
    from .audio import read_wav

    try:
        return read_wav(payload)
    except ValueError:
        return None


def pcm16_to_float(payload: bytes) -> np.ndarray:
    if len(payload) % 2:
        payload = payload[:-1]
    return np.frombuffer(payload, dtype="<i2").astype(np.float32) / 32768.0


# Live sessions are short-lived; the route layer prunes idle ones.
_SESSIONS: dict[str, StreamingSession] = {}
_MAX_SESSIONS = 32


def get_session(session_id: str, config: StreamingConfig | None = None) -> StreamingSession:
    session = _SESSIONS.get(session_id)
    if session is None:
        session = StreamingSession(config=config or StreamingConfig())
        _SESSIONS[session_id] = session
        if len(_SESSIONS) > _MAX_SESSIONS:
            oldest = min(_SESSIONS, key=lambda key: _SESSIONS[key].created_at)
            _SESSIONS.pop(oldest, None)
    return session


def drop_session(session_id: str) -> None:
    _SESSIONS.pop(session_id, None)


def active_sessions() -> int:
    return len(_SESSIONS)
