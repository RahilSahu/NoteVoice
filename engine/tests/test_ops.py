"""Operational behaviour of the engine: backpressure and health reporting."""

from __future__ import annotations

import io
import threading
import wave

from fastapi.testclient import TestClient

from notevoice_engine import app as app_module

client = TestClient(app_module.app)


def _wav_bytes() -> bytes:
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(16000)
        handle.writeframes(b"\x00\x00" * 1600)
    return buffer.getvalue()


def test_busy_engine_answers_503_with_retry_after(monkeypatch):
    slots = threading.BoundedSemaphore(1)
    slots.acquire()
    monkeypatch.setattr(app_module, "_slots", slots)

    response = client.post("/tts", json={"text": "hello there"})

    assert response.status_code == 503
    assert "busy" in response.json()["detail"]
    assert response.headers["retry-after"] == "2"


def test_slot_is_released_after_a_generation(monkeypatch):
    slots = threading.BoundedSemaphore(1)
    monkeypatch.setattr(app_module, "_slots", slots)

    response = client.post("/tts", json={"text": "hello there"})

    assert response.status_code == 200, response.text
    assert slots.acquire(blocking=False) is True
    slots.release()


def test_live_caption_chunks_are_not_gated(monkeypatch):
    slots = threading.BoundedSemaphore(1)
    slots.acquire()
    monkeypatch.setattr(app_module, "_slots", slots)

    # Live captions stay responsive while every heavy slot is taken.
    response = client.post(
        "/stt/chunk",
        files={"audio": ("chunk.wav", _wav_bytes(), "audio/wav")},
        data={"session_id": "ops-test"},
    )

    assert response.status_code == 200, response.text


def test_health_reports_the_admission_gate():
    health = client.get("/health").json()

    assert health["max_concurrency"] >= 1
    assert health["available_slots"] >= 0
