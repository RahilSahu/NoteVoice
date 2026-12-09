import numpy as np
import pytest
from fastapi.testclient import TestClient

from notevoice_engine.app import app
from notevoice_engine.audio import wav_bytes
from notevoice_engine.streaming import StreamingConfig, StreamingSession, pcm16_to_float

client = TestClient(app)


def speech_chunk(seconds=0.5, rate=16000, freq=220.0, amp=0.35):
    t = np.arange(int(seconds * rate), dtype=np.float32) / rate
    return (amp * np.sin(2 * np.pi * freq * t)).astype(np.float32)


def test_session_emits_partials_with_monotonic_times():
    session = StreamingSession(
        config=StreamingConfig(model="mock", language="en", window_ms=3000, hop_ms=500)
    )
    events = []
    for _ in range(8):
        events.append(session.push(speech_chunk(), 16000))
    final = session.finish()

    assert any(event["partial"] for event in events), "no partial hypotheses were produced"
    assert final["final"] is True
    assert final["text"].strip()
    starts = [segment["start_ms"] for segment in final["segments"]]
    assert starts == sorted(starts), "segment times must be monotonic"
    assert final["duration_ms"] >= 3500


def test_pcm16_conversion_roundtrip():
    samples = np.array([0.0, 0.5, -0.5], dtype=np.float32)
    payload = (samples * 32767.0).astype("<i2").tobytes()
    decoded = pcm16_to_float(payload)
    assert np.allclose(decoded, samples, atol=1e-4)


def test_chunk_endpoint_streams_partials_then_final():
    session_id = "pytest-stream"
    for index in range(4):
        payload = wav_bytes(speech_chunk(), 16000)
        response = client.post(
            "/stt/chunk",
            files={"audio": (f"chunk{index}.wav", payload, "audio/wav")},
            data={"session_id": session_id, "model": "whisper-base", "language": "en"},
        )
        assert response.status_code == 200
        body = response.json()
        assert body["final"] is False
        assert body["type"] == "partial"

    final = client.post(
        "/stt/chunk",
        files={"audio": ("tail.wav", wav_bytes(speech_chunk(), 16000), "audio/wav")},
        data={"session_id": session_id, "final": "true"},
    )
    assert final.status_code == 200
    body = final.json()
    assert body["final"] is True
    assert body["text"].strip()


def test_chunk_endpoint_rejects_bad_audio():
    response = client.post(
        "/stt/chunk",
        files={"audio": ("x.wav", b"nope", "audio/wav")},
        data={"session_id": "bad"},
    )
    assert response.status_code == 400


def test_websocket_stream_returns_partial_and_final():
    with client.websocket_connect("/stt/stream?model=mock&language=en") as socket:
        ready = socket.receive_json()
        assert ready["type"] == "ready"
        assert ready["sample_rate"] == 16000

        for _ in range(6):
            pcm = (speech_chunk() * 32767.0).astype("<i2").tobytes()
            socket.send_bytes(pcm)
        partial = socket.receive_json()
        assert partial["type"] == "partial"
        assert "text" in partial

        socket.send_json({"type": "stop"})
        while True:
            frame = socket.receive_json()
            if frame["type"] == "final":
                assert frame["final"] is True
                break


@pytest.mark.parametrize("question,expected", [("When do we ship?", "Friday")])
def test_chat_is_grounded_in_transcript(question, expected):
    transcript = (
        "[00:00] Ada: We ship the privacy release on Friday.\n"
        "[00:12] Grace: Retention stays at ninety days.\n"
        "[00:30] Ada: Legal approved the deployment."
    )
    response = client.post("/chat", json={"question": question, "transcript": transcript})
    assert response.status_code == 200
    body = response.json()
    assert expected in body["answer"]
    assert body["citations"]
    assert body["citations"][0]["index"] == 0
    assert body["grounded"] is True


def test_chat_handles_unanswerable_question():
    response = client.post(
        "/chat",
        json={"question": "What is the capital of France?", "transcript": "We ship on Friday."},
    )
    assert response.status_code == 200
    assert response.json()["grounded"] is False


def test_chat_rejects_empty_input():
    assert client.post("/chat", json={"question": "", "transcript": "x"}).status_code == 400


def test_models_inventory_lists_engines_and_disk():
    response = client.get("/models")
    assert response.status_code == 200
    body = response.json()
    names = {model["name"] for model in body["models"]}
    assert {"kokoro-82m-int8", "whisper-cpp-base-en", "parakeet-tdt-0.6b-v3", "qwen3-4b"} <= names
    assert body["disk"]["disk_total_bytes"] > 0
    assert "download_allowed" in body


def test_model_download_can_be_locked_off(monkeypatch):
    monkeypatch.setenv("NOTEVOICE_ALLOW_MODEL_DOWNLOAD", "0")
    response = client.post("/models/whisper-cpp-base-en/download", json={})
    assert response.status_code == 403
    assert "NOTEVOICE_ALLOW_MODEL_DOWNLOAD" in response.json()["detail"]


def test_model_download_refuses_custom_urls():
    response = client.post("/models/whisper-cpp-base-en/download", json={"url": "https://example.invalid/evil.bin"})
    assert response.status_code == 400
    assert "custom download URLs" in response.json()["detail"]


def test_model_unload_keeps_files():
    response = client.post("/models/whisper-base/unload")
    assert response.status_code == 200
    assert response.json()["files_kept"] is True


def test_unload_unknown_model_returns_404():
    assert client.post("/models/not-a-model/download", json={}).status_code == 404
    assert client.post("/models/not-a-model/download", json={"url": "https://example.invalid/x"}).status_code == 400
