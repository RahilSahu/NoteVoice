import numpy as np
import pytest

from notevoice_engine.effects import PRESETS, apply_effects, resolve_chain


def tone(seconds=0.4, rate=24000, freq=220.0, amp=0.3):
    t = np.arange(int(seconds * rate), dtype=np.float32) / rate
    return (amp * np.sin(2 * np.pi * freq * t)).astype(np.float32)


@pytest.mark.parametrize("preset", sorted(PRESETS))
def test_presets_keep_length_and_range(preset):
    source = tone()
    out = apply_effects(source, 24000, PRESETS[preset])
    assert len(out) == len(source)
    assert np.all(np.isfinite(out))
    assert float(np.max(np.abs(out))) <= 1.0


def test_empty_chain_is_identity():
    source = tone()
    out = apply_effects(source, 24000, None)
    assert np.allclose(out, source)


def test_unknown_effect_is_ignored():
    source = tone()
    out = apply_effects(source, 24000, [{"kind": "not-a-real-effect", "amount": 0.9}])
    assert np.allclose(out, source)


def test_gain_increases_and_decreases_level():
    source = tone()
    louder = apply_effects(source, 24000, [{"kind": "gain", "amount": 1.0}])
    quieter = apply_effects(source, 24000, [{"kind": "gain", "amount": 0.0}])
    assert np.sqrt(np.mean(louder**2)) > np.sqrt(np.mean(source**2))
    assert np.sqrt(np.mean(quieter**2)) < np.sqrt(np.mean(source**2))


def test_lowpass_reduces_high_frequency_energy():
    high = tone(freq=6000.0)
    filtered = apply_effects(high, 24000, [{"kind": "lowpass", "amount": 0.95}])
    assert np.sqrt(np.mean(filtered**2)) < np.sqrt(np.mean(high**2))


def test_compression_limits_peaks():
    loud = tone(amp=0.95, seconds=0.5)
    out = apply_effects(loud, 24000, [{"kind": "compression", "amount": 1.0}])
    assert float(np.max(np.abs(out))) <= 1.0


def test_resolve_chain_expands_named_presets():
    chain = resolve_chain([{"kind": "radio"}])
    assert chain and all("kind" in effect for effect in chain)


def test_chain_is_deterministic():
    source = tone()
    first = apply_effects(source, 24000, PRESETS["radio"])
    second = apply_effects(source, 24000, PRESETS["radio"])
    assert np.array_equal(first, second)
