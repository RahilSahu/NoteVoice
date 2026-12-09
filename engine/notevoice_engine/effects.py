"""Post-processing effects chain (Spotify-pedalboard compatible shape).

An effect is ``{"kind": "...", "amount": 0.0..1.0}``. Chains are applied in
order after synthesis, so versions can share one source take and differ only
by their effects — exactly the provenance model the gateway stores.
"""

from __future__ import annotations

from typing import Iterable

import numpy as np

PRESETS: dict[str, list[dict]] = {
    "robotic": [{"kind": "robot", "amount": 0.65}],
    "radio": [
        {"kind": "highpass", "amount": 0.55},
        {"kind": "lowpass", "amount": 0.45},
        {"kind": "compression", "amount": 0.7},
    ],
    "echo-chamber": [{"kind": "reverb", "amount": 0.75}],
    "deep-voice": [{"kind": "pitch", "amount": 0.35}],
    "telephone": [{"kind": "telephone", "amount": 0.85}],
    "podcast": [
        {"kind": "highpass", "amount": 0.4},
        {"kind": "compression", "amount": 0.55},
        {"kind": "gain", "amount": 0.62},
    ],
    "whisper-room": [
        {"kind": "lowpass", "amount": 0.6},
        {"kind": "reverb", "amount": 0.3},
    ],
}

SUPPORTED = {
    "gain", "lowpass", "highpass", "telephone", "delay", "reverb",
    "chorus", "compression", "robot", "pitch",
}


def _amount(effect: dict) -> float:
    try:
        value = float(effect.get("amount", 0.5))
    except (TypeError, ValueError):
        value = 0.5
    return float(np.clip(value, 0.0, 1.0))


def _one_pole_lowpass(x: np.ndarray, cutoff_hz: float, sr: int, passes: int = 2) -> np.ndarray:
    cutoff = max(20.0, min(cutoff_hz, sr / 2.0 - 100.0))
    alpha = 1.0 - np.exp(-2.0 * np.pi * cutoff / sr)
    y = x.astype(np.float64)
    for _ in range(passes):
        out = np.empty_like(y)
        state = 0.0
        for i in range(len(y)):
            state += alpha * (y[i] - state)
            out[i] = state
        y = out
    return y.astype(np.float32)


def _one_pole_highpass(x: np.ndarray, cutoff_hz: float, sr: int, passes: int = 2) -> np.ndarray:
    cutoff = max(10.0, min(cutoff_hz, sr / 2.0 - 100.0))
    alpha = 1.0 - np.exp(-2.0 * np.pi * cutoff / sr)
    y = x.astype(np.float64)
    for _ in range(passes):
        out = np.empty_like(y)
        state = 0.0
        previous = 0.0
        for i in range(len(y)):
            state = alpha * (state + y[i] - previous)
            previous = y[i]
            out[i] = state
        y = out
    return y.astype(np.float32)


def _delay(x: np.ndarray, sr: int, seconds: float, feedback: float, wet: float) -> np.ndarray:
    delay = max(1, int(sr * seconds))
    out = x.astype(np.float32).copy()
    if delay >= len(out):
        return out
    for i in range(delay, len(out)):
        out[i] += out[i - delay] * feedback
    return ((1.0 - wet) * x + wet * out).astype(np.float32)


def _reverb(x: np.ndarray, sr: int, amount: float) -> np.ndarray:
    combs = [0.0297, 0.0371, 0.0411, 0.0437]
    wet = np.zeros_like(x, dtype=np.float32)
    for seconds in combs:
        wet += _delay(x, sr, seconds, feedback=0.55 + 0.3 * amount, wet=1.0) / len(combs)
    # Allpass diffusion for a smoother tail.
    allpass_delay = max(1, int(sr * 0.005))
    diffused = wet.copy()
    for i in range(allpass_delay, len(diffused)):
        diffused[i] = -0.6 * diffused[i] + wet[i - allpass_delay] + 0.6 * diffused[i - allpass_delay]
    return ((1.0 - 0.6 * amount) * x + 0.6 * amount * diffused).astype(np.float32)


def _chorus(x: np.ndarray, sr: int, amount: float) -> np.ndarray:
    out = x.astype(np.float32).copy()
    depth = int(sr * 0.0025 * (0.4 + amount))
    rate = 0.6
    t = np.arange(len(x), dtype=np.float32) / sr
    for voice in range(3):
        offset = int(sr * (0.012 + 0.004 * voice))
        modulation = (depth * np.sin(2 * np.pi * rate * t + voice)).astype(np.int32)
        indices = np.arange(len(x)) - offset - modulation
        indices = np.clip(indices, 0, len(x) - 1)
        out += x[indices] * (0.18 * amount)
    return out.astype(np.float32)


def _compress(x: np.ndarray, sr: int, amount: float) -> np.ndarray:
    threshold = 10 ** (-22.0 / 20.0)
    ratio = 1.0 + 5.0 * amount
    attack = np.exp(-1.0 / (sr * 0.005))
    release = np.exp(-1.0 / (sr * 0.09))
    out = np.empty_like(x, dtype=np.float32)
    envelope = 0.0
    for i in range(len(x)):
        level = abs(float(x[i]))
        coefficient = attack if level > envelope else release
        envelope = coefficient * envelope + (1.0 - coefficient) * level
        if envelope > threshold and envelope > 1e-9:
            target = threshold + (envelope - threshold) / ratio
            gain = target / envelope
        else:
            gain = 1.0
        out[i] = x[i] * gain
    makeup = 1.0 + 0.35 * amount
    peak = float(np.max(np.abs(out))) if out.size else 0.0
    if peak > 0.99:
        out = out * (0.99 / peak)
    return (out * makeup).astype(np.float32)


def _pitch(x: np.ndarray, sr: int, amount: float) -> np.ndarray:
    """Cheap pitch shift: rate change followed by length restoration."""
    semitones = -12.0 * amount
    ratio = 2.0 ** (semitones / 12.0)
    if abs(ratio - 1.0) < 1e-3 or len(x) == 0:
        return x.astype(np.float32)
    positions = np.arange(0, len(x), ratio, dtype=np.float64)
    shifted = np.interp(positions, np.arange(len(x), dtype=np.float64), x).astype(np.float32)
    if len(shifted) >= len(x):
        return shifted[: len(x)]
    return np.pad(shifted, (0, len(x) - len(shifted))).astype(np.float32)


def apply_effects(samples: np.ndarray, sample_rate: int, chain: Iterable[dict] | None) -> np.ndarray:
    x = np.asarray(samples, dtype=np.float32).reshape(-1)
    if not chain:
        return x
    for effect in chain:
        if not isinstance(effect, dict):
            continue
        kind = str(effect.get("kind", "")).lower()
        amount = _amount(effect)
        if kind == "gain":
            x = x * (10 ** (((amount - 0.5) * 24.0) / 20.0))
        elif kind == "lowpass":
            x = _one_pole_lowpass(x, 200.0 + (1.0 - amount) * 11800.0, sample_rate)
        elif kind == "highpass":
            x = _one_pole_highpass(x, 20.0 + amount * 1000.0, sample_rate)
        elif kind == "telephone":
            x = _one_pole_highpass(x, 300.0, sample_rate)
            x = _one_pole_lowpass(x, 3400.0, sample_rate)
            x = x * (0.6 + 0.4 * amount)
        elif kind == "delay":
            x = _delay(x, sample_rate, 0.12 + 0.2 * amount, feedback=0.35, wet=amount)
        elif kind == "reverb":
            x = _reverb(x, sample_rate, amount)
        elif kind == "chorus":
            x = _chorus(x, sample_rate, amount)
        elif kind == "compression":
            x = _compress(x, sample_rate, amount)
        elif kind == "robot":
            t = np.arange(len(x), dtype=np.float32) / sample_rate
            modulator = np.cos(2 * np.pi * (35.0 + 70.0 * amount) * t)
            x = (x * (0.55 + 0.45 * modulator)).astype(np.float32)
        elif kind == "pitch":
            x = _pitch(x, sample_rate, amount)
        # Unknown kinds are ignored so new effects can ship without breaking
        # stored chains.

    peak = float(np.max(np.abs(x))) if len(x) else 0.0
    if peak > 1.0:
        x = x / peak
    return np.nan_to_num(x, nan=0.0, posinf=1.0, neginf=-1.0).astype(np.float32)


def resolve_chain(chain: Iterable[dict] | None) -> list[dict]:
    resolved: list[dict] = []
    for effect in chain or []:
        if isinstance(effect, str):
            resolved.extend(PRESETS.get(effect, []))
        elif isinstance(effect, dict) and effect.get("kind") in PRESETS:
            resolved.extend(PRESETS[str(effect["kind"])])
        elif isinstance(effect, dict):
            resolved.append(effect)
    return resolved
