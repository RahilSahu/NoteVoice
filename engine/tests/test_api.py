import numpy as np
from fastapi.testclient import TestClient

from notevoice_engine.app import app
from notevoice_engine.audio import wav_bytes

client = TestClient(app)


def tone(seconds=0.6, rate=16000, freq=300.0, amp=0.4):
    t = np.arange(int(seconds * rate), dtype=np.float32) / rate
    return (amp * np.sin(2 * np.pi * freq * t)).astype(np.float32)


def speech_like_wav() -> bytes:
    silence = np.zeros(4000, dtype=np.float32)
    speech = tone(0.7)
    more_silence = np.zeros(4000, dtype=np.float32)
    return wav_bytes(np.concatenate([silence, speech, more_silence]), 16000)


def test_health_reports_native_and_engines():
    response = client.get("/health")
    assert response.status_code == 200
    payload = response.json()
    assert payload["status"] == "ok"
    assert payload["service"] == "notevoice-engine"
    assert "native" in payload and "available" in payload["native"]
    assert payload["engines"]["tts"]
    assert payload["engines"]["stt"]


def test_engine_catalog_marks_availability():
    response = client.get("/engines")
    assert response.status_code == 200
    tts = response.json()["tts"]
    mock = next(entry for entry in tts if entry["name"] == "mock")
    assert mock["available"] is True


def test_tts_returns_playable_wav():
    response = client.post(
        "/tts",
        json={"text": "Hello from NoteVoice. This runs locally.", "engine": "mock", "seed": 3},
    )
    assert response.status_code == 200
    assert response.headers["content-type"] == "audio/wav"
    assert response.content[:4] == b"RIFF"
    assert int(response.headers["x-notevoice-chunks"]) >= 1
    assert response.headers["x-notevoice-engine"] == "mock"

    from io import BytesIO

    parsed = client.post("/diarize", files={"audio": ("a.wav", BytesIO(response.content), "audio/wav")})
    assert parsed.status_code == 200


def test_tts_applies_effects_and_long_text():
    text = " ".join(f"Sentence {i} of the long script." for i in range(40))
    response = client.post(
        "/tts",
        json={
            "text": text,
            "engine": "mock",
            "chunk_chars": 160,
            "effects": [{"kind": "radio", "amount": 0.5}],
        },
    )
    assert response.status_code == 200
    assert response.content[:4] == b"RIFF"
    assert int(response.headers["x-notevoice-chunks"]) > 1


def test_tts_rejects_empty_text():
    assert client.post("/tts", json={"text": "  "}).status_code == 400


def test_stt_returns_segments():
    response = client.post(
        "/stt",
        files={"audio": ("meeting.wav", speech_like_wav(), "audio/wav")},
        data={"model": "whisper-base", "language": "en", "diarize": "true"},
    )
    assert response.status_code == 200
    payload = response.json()
    assert payload["text"].strip()
    assert payload["segments"]
    assert all("start_ms" in segment for segment in payload["segments"])
    assert all(segment["speaker"].startswith("Speaker") for segment in payload["segments"])


def test_stt_rejects_bad_audio():
    response = client.post("/stt", files={"audio": ("x.wav", b"nope", "audio/wav")})
    assert response.status_code == 400


def test_summarize_and_refine():
    transcript = (
        "[00:00] Ada: We decided to keep recordings on-premises.\n"
        "[00:10] Grace: I'll prepare the audit summary by Friday.\n"
    )
    summary = client.post("/llm/summarize", json={"transcript": transcript, "title": "Review"})
    assert summary.status_code == 200
    body = summary.json()
    assert body["content_md"]
    assert body["actions"]
    assert body["provider"] == "local"

    refined = client.post("/llm/refine", json={"text": "um so we, uh, ship it"})
    assert refined.status_code == 200
    assert refined.json()["text"] == "We ship it."

    empty = client.post("/llm/summarize", json={"transcript": ""})
    assert empty.status_code == 400


def test_chunking_endpoint():
    response = client.post("/chunk", json={"text": "One. Two. Three.", "max_chars": 8})
    assert response.status_code == 200
    body = response.json()
    assert body["count"] == len(body["chunks"])
    assert body["count"] >= 2


def test_diarize_endpoint():
    response = client.post(
        "/diarize", files={"audio": ("m.wav", speech_like_wav(), "audio/wav")}
    )
    assert response.status_code == 200
    body = response.json()
    assert "turns" in body and "speakers" in body


def test_effects_and_presets_endpoints():
    presets = client.get("/effects/presets")
    assert presets.status_code == 200
    assert "radio" in presets.json()["presets"]
    assert client.get("/voices/presets").status_code == 200
    assert client.get("/templates").status_code == 200
