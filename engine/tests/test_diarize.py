import numpy as np

from notevoice_engine.audio import regions_from_vad
from notevoice_engine.diarize import assign_to_segments, diarize


def tone(freq, seconds, rate=16000, amp=0.35):
    t = np.arange(int(seconds * rate), dtype=np.float32) / rate
    return (amp * np.sin(2 * np.pi * freq * t)).astype(np.float32)


def alternating_conversation():
    rate = 16000
    silence = np.zeros(int(0.4 * rate), dtype=np.float32)
    parts = [silence, tone(200, 0.6), silence, tone(1200, 0.6), silence, tone(200, 0.6), silence]
    return np.concatenate(parts), rate


def test_regions_detects_speech():
    samples, rate = alternating_conversation()
    regions = regions_from_vad(samples, rate)
    assert len(regions) >= 2


def test_diarization_separates_two_voices():
    samples, rate = alternating_conversation()
    turns = diarize(samples, rate)
    assert turns
    speakers = {turn.speaker for turn in turns}
    assert len(speakers) == 2, f"expected two speakers, got {speakers}"
    assert all(turn.end_ms > turn.start_ms for turn in turns)


def test_diarization_handles_silence():
    assert diarize(np.zeros(16000, dtype=np.float32), 16000) == []


def test_assign_to_segments_uses_overlap():
    samples, rate = alternating_conversation()
    turns = diarize(samples, rate)
    segments = [
        {"start_ms": turns[0].start_ms + 50, "end_ms": turns[0].end_ms - 50, "speaker": ""},
        {"start_ms": turns[-1].start_ms + 20, "end_ms": turns[-1].end_ms - 20, "speaker": ""},
    ]
    assigned = assign_to_segments(segments, turns)
    assert all(segment["speaker"] for segment in assigned)
