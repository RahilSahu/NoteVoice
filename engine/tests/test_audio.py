import numpy as np

from notevoice_engine.audio import (
    crossfade_concat,
    duck_mix,
    normalize,
    read_wav,
    resample,
    wav_bytes,
)


def tone(seconds=0.5, rate=24000, freq=440.0, amp=0.4):
    t = np.arange(int(seconds * rate), dtype=np.float32) / rate
    return (amp * np.sin(2 * np.pi * freq * t)).astype(np.float32)


def test_wav_roundtrip():
    source = tone()
    parsed = read_wav(wav_bytes(source, 24000))
    assert parsed.sample_rate == 24000
    assert len(parsed.samples) == len(source)
    assert np.max(np.abs(parsed.samples - source)) < 1e-3


def test_wav_float32_roundtrip():
    source = tone()
    parsed = read_wav(wav_bytes(source, 48000, float32=True))
    assert parsed.sample_rate == 48000
    assert np.allclose(parsed.samples, source, atol=1e-6)


def test_invalid_wav_raises():
    try:
        read_wav(b"not a wav")
    except ValueError as error:
        assert "WAVE" in str(error)
    else:
        raise AssertionError("expected ValueError")


def test_crossfade_length_is_shortened_by_overlap():
    a = tone(0.5)
    b = tone(0.5)
    joined = crossfade_concat([a, b], 24000, crossfade_ms=45)
    fade = int(24000 * 0.045)
    assert len(joined) == len(a) + len(b) - fade
    assert np.max(np.abs(joined)) <= 1.0


def test_crossfade_single_and_empty():
    a = tone(0.2)
    assert np.array_equal(crossfade_concat([a], 24000), a)
    assert len(crossfade_concat([], 24000)) == 0


def test_resample_changes_length():
    source = tone(0.5, rate=48000)
    out = resample(source, 48000, 16000)
    assert abs(len(out) - len(source) / 3) < 200


def test_normalize_peaks():
    loud = tone(amp=4.0)
    out = normalize(loud, 0.9)
    assert abs(float(np.max(np.abs(out))) - 0.9) < 1e-3


def test_duck_mix_bounds_and_length():
    mic = tone(0.3, freq=300, amp=0.5)
    system = tone(0.2, freq=200, amp=0.5)
    mixed = duck_mix(mic, system)
    assert len(mixed) == max(len(mic), len(system))
    assert np.max(np.abs(mixed)) <= 1.0
