"""Speaker segmentation ("who said what") without cloud services.

Turn detection uses the C++/NumPy energy VAD, then each turn is described by
cheap spectral features (zero-crossing rate, spectral centroid, level) and
clustered with deterministic 1-D k-means. This is intentionally model-free:
it works on an air-gapped box, labels are stable, and an optional embedding
model can replace it later behind the same response shape.
"""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np

from .audio import regions_from_vad


@dataclass
class Turn:
    start_ms: int
    end_ms: int
    speaker: str = "Speaker 1"


def _features(segment: np.ndarray, sample_rate: int) -> np.ndarray:
    if segment.size == 0:
        return np.zeros(3, dtype=np.float64)
    rms = float(np.sqrt(np.mean(segment**2) + 1e-12))
    level = 20.0 * np.log10(rms + 1e-9)
    signs = np.signbit(segment)
    zcr = float(np.mean(signs[1:] != signs[:-1])) if segment.size > 1 else 0.0
    window = np.hanning(len(segment))
    spectrum = np.abs(np.fft.rfft(segment * window))
    freqs = np.fft.rfftfreq(len(segment), 1.0 / sample_rate)
    total = float(np.sum(spectrum) + 1e-9)
    centroid = float(np.sum(freqs * spectrum) / total)
    return np.array([centroid / 1000.0, zcr * 10.0, level / 40.0], dtype=np.float64)


def _kmeans(points: np.ndarray, k: int, iterations: int = 25) -> np.ndarray:
    """Deterministic 1-D-ish k-means seeded from the value range."""
    if len(points) <= k:
        return np.arange(len(points)) % max(1, k)
    # Seed on the primary feature (spectral centroid) spread.
    primary = points[:, 0]
    order = np.argsort(primary)
    seeds = [points[order[int((i + 0.5) * len(order) / k)]] for i in range(k)]
    centers = np.stack(seeds)
    labels = np.zeros(len(points), dtype=np.int64)
    for _ in range(iterations):
        distances = np.linalg.norm(points[:, None, :] - centers[None, :, :], axis=2)
        labels = np.argmin(distances, axis=1)
        for index in range(k):
            members = points[labels == index]
            if len(members):
                centers[index] = members.mean(axis=0)
    return labels


def _cluster_count(points: np.ndarray, max_speakers: int) -> int:
    if len(points) < 2:
        return 1
    spread = float(np.std(points[:, 0]))
    if spread < 0.18:
        return 1
    # At least two voices once the timbre spread is meaningful, capped by the
    # number of turns and the caller's ceiling.
    return int(max(2, min(max_speakers, len(points) // 2, len(points))))


def diarize(
    samples: np.ndarray,
    sample_rate: int,
    max_speakers: int = 4,
    threshold_db: float = -42.0,
    gap_ms: int = 380,
    speakers: int | None = None,
) -> list[Turn]:
    """Clusters speech turns by timbre. ``speakers`` fixes the count when the user knows it."""
    data = np.asarray(samples, dtype=np.float32).reshape(-1)
    regions = regions_from_vad(data, sample_rate, threshold_db=threshold_db, gap_ms=gap_ms)
    if not regions:
        return []

    turns: list[Turn] = []
    for start_ms, end_ms in regions:
        start = int(start_ms * sample_rate / 1000)
        end = int(end_ms * sample_rate / 1000)
        if end <= start:
            continue
        turns.append(Turn(start_ms=start_ms, end_ms=end_ms, speaker=""))

    features = []
    for turn, (start_ms, end_ms) in zip(turns, regions):
        start = int(start_ms * sample_rate / 1000)
        end = int(end_ms * sample_rate / 1000)
        features.append(_features(data[start:end], sample_rate))
    matrix = np.stack(features)

    if speakers and speakers > 0:
        k = int(max(1, min(speakers, len(turns))))
    else:
        k = _cluster_count(matrix, max_speakers)
    labels = _kmeans(matrix, k) if k > 1 else np.zeros(len(turns), dtype=np.int64)

    # Stable labels by first appearance.
    mapping: dict[int, int] = {}
    for label in labels:
        if int(label) not in mapping:
            mapping[int(label)] = len(mapping) + 1
    for turn, label in zip(turns, labels):
        turn.speaker = f"Speaker {mapping[int(label)]}"
    return turns


def assign_to_segments(segments: list[dict], turns: list[Turn]) -> list[dict]:
    """Maps diarised turns onto transcript segments by overlapping midpoints."""
    for segment in segments:
        midpoint = (segment.get("start_ms", 0) + segment.get("end_ms", 0)) / 2
        best: Turn | None = None
        best_distance = float("inf")
        for turn in turns:
            if turn.start_ms <= midpoint <= turn.end_ms:
                best = turn
                best_distance = 0.0
                break
            distance = min(abs(midpoint - turn.start_ms), abs(midpoint - turn.end_ms))
            if distance < best_distance:
                best_distance = distance
                best = turn
        if best is not None and best_distance <= 2500:
            segment["speaker"] = best.speaker
    return segments
