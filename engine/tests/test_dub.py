"""Dubbing pipeline on the offline demo engines (no model weights needed)."""

from __future__ import annotations

import shutil
import subprocess
import time

import numpy as np
import pytest
from fastapi.testclient import TestClient

from notevoice_engine import dub
from notevoice_engine.app import app
from notevoice_engine.audio import wav_bytes
from notevoice_engine.config import settings

client = TestClient(app)
needs_ffmpeg = pytest.mark.skipif(shutil.which("ffmpeg") is None, reason="ffmpeg not installed")


def _speechlike(seconds: float, rate: int = 16000, seed: int = 1) -> np.ndarray:
    t = np.arange(int(seconds * rate)) / rate
    envelope = 0.5 + 0.5 * np.sin(2 * np.pi * 3 * t)
    return (0.4 * envelope * np.sin(2 * np.pi * (140 + seed * 30) * t)).astype(np.float32)


@pytest.fixture()
def data_dir(tmp_path, monkeypatch):
    monkeypatch.setattr(settings, "data_dir", tmp_path / "data")
    monkeypatch.setattr(settings, "models_dir", tmp_path / "models")
    monkeypatch.setattr(settings, "allow_mock", True)
    return tmp_path


def _wait(job_id: str) -> dict:
    deadline = time.time() + 60
    while time.time() < deadline:
        job = dub.get_job(job_id)
        if job["state"] not in {"queued", "running"}:
            return job
        time.sleep(0.05)
    raise AssertionError("job did not finish")


def test_build_lines_merges_at_pauses_and_splits_sentences():
    lines = dub.build_lines([
        (0, 900, "Hello and"), (1000, 2000, "welcome."), (2100, 3000, "Next item"), (5000, 6000, "is late."),
    ])
    assert [line["source_text"] for line in lines] == ["Hello and welcome.", "Next item", "is late."]
    assert lines[0]["id"] == "l0000" and lines[0]["end_ms"] == 2000


def test_paste_srt_assigns_by_overlap_and_respects_locks(data_dir):
    project = {
        "id": "a" * 12, "title": "t", "created_at": 0, "source": {"path": "/x", "duration_ms": 9000},
        "target_language": "hi", "voice": {"mode": "library"}, "lines": dub.build_lines([
            (0, 2000, "One."), (2500, 4000, "Two."), (5000, 7000, "Three."),
        ]),
    }
    project["lines"][2]["locked"] = True
    dub.save(project)
    srt = "1\n00:00:00,100 --> 00:00:01,900\nएक\n\n2\n00:00:02,600 --> 00:00:03,900\nदो\n\n3\n00:00:05,000 --> 00:00:06,000\nतीन\n"
    preview = dub.paste("a" * 12, srt)
    assert len(preview["changes"]) == 3 and preview["skipped_locked"] == ["l0002"]
    assert dub.load("a" * 12)["lines"][0]["text"] == ""  # preview does not write
    dub.paste("a" * 12, srt, apply=True)
    lines = dub.load("a" * 12)["lines"]
    assert [line["text"] for line in lines] == ["एक", "दो", ""]
    numbered = dub.paste("a" * 12, "1. uno\n2. dos")
    assert [c["after"] for c in numbered["changes"]] == ["uno", "dos"]


def test_cloning_requires_consent(data_dir, tmp_path):
    source = tmp_path / "a.wav"
    source.write_bytes(wav_bytes(_speechlike(2), 16000))
    with pytest.raises(dub.DubError, match="consent"):
        dub.create(str(source), "x", "hi", voice_mode="clone", consent=False)


@needs_ffmpeg
def test_full_pipeline_on_demo_engines(data_dir, tmp_path):
    rate = 16000
    audio = np.concatenate([_speechlike(1.5), np.zeros(int(rate * 0.8), np.float32), _speechlike(1.2, seed=2)])
    wav = tmp_path / "talk.wav"
    wav.write_bytes(wav_bytes(audio, rate))
    video = tmp_path / "talk.mp4"
    subprocess.run(
        ["ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=160x90:d=3.6",
         "-i", str(wav), "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", str(video)],
        check=True,
    )
    created = client.post("/dub/projects", json={
        "source_path": str(video), "title": "Demo talk", "target_language": "es",
        "voice_mode": "clone", "consent": True, "copy_source": True,
    })
    assert created.status_code == 200, created.text
    project_id = created.json()["project"]["id"]
    assert _wait(created.json()["job"]["id"])["state"] == "done"
    body = client.get(f"/dub/projects/{project_id}").json()
    assert body["project"]["source"]["has_video"] is True
    lines = body["project"]["lines"]
    assert lines, "the demo transcriber should produce lines"
    assert (settings.data_dir / "dubs" / project_id / "speaker.wav").exists()

    for line in lines:
        assert client.patch(f"/dub/projects/{project_id}/lines/{line['id']}", json={"text": "Hola equipo."}).status_code == 200
    job = client.post(f"/dub/projects/{project_id}/generate", json={}).json()["job"]
    assert _wait(job["id"])["state"] == "done", dub.get_job(job["id"])
    lines = client.get(f"/dub/projects/{project_id}").json()["project"]["lines"]
    assert all(line["take"] and not line["stale"] for line in lines)
    assert all(line["take"]["speed"] <= dub.MAX_SPEEDUP for line in lines)

    # Editing a line makes its take stale; export refuses until regenerated or skipped.
    client.patch(f"/dub/projects/{project_id}/lines/{lines[0]['id']}", json={"text": "Otra cosa."})
    job = client.post(f"/dub/projects/{project_id}/export", json={"format": "wav"}).json()["job"]
    failed = _wait(job["id"])
    assert failed["state"] == "failed" and "changed since it was voiced" in failed["error"]
    job = client.post(f"/dub/projects/{project_id}/export", json={"format": "mp4", "skip_stale": True}).json()["job"]
    assert _wait(job["id"])["state"] == "done", dub.get_job(job["id"])
    exported = settings.data_dir / "dubs" / project_id / "exports" / "Demo-talk.es.mp4"
    assert exported.exists() and exported.stat().st_size > 1000
    probe = subprocess.run(["ffmpeg", "-hide_banner", "-i", str(exported)], capture_output=True, text=True).stderr
    assert "Video: h264" in probe and "(spa)" in probe

    job = client.post(f"/dub/projects/{project_id}/export", json={"format": "srt"}).json()["job"]
    assert _wait(job["id"])["state"] == "done"
    srt = (settings.data_dir / "dubs" / project_id / "exports" / "Demo-talk.es.srt").read_text()
    assert srt.startswith("1\n00:00:") and "Otra cosa." in srt

    assert client.delete(f"/dub/projects/{project_id}").json()["deleted"] is True
    assert client.get(f"/dub/projects/{project_id}").status_code == 404


def test_invalid_ids_and_formats_are_rejected(data_dir):
    assert client.get("/dub/projects/../../etc").status_code == 404
    assert client.get("/dub/projects/not-an-id").status_code == 400
    assert client.post("/dub/projects/aaaaaaaaaaaa/export", json={"format": "exe"}).status_code == 400


def test_voice_design_starting_points_and_details():
    from notevoice_engine import voice_design

    points = client.get("/voices/design/starting-points").json()["starting_points"]
    assert len(points) == 13 and {p["id"] for p in points} >= {"narrator", "villain", "streamer"}
    sage = next(p for p in points if p["id"] == "sage")
    details = voice_design.describe(sage["description"])["details"]
    assert details == {"gender": "male", "age": "older", "pitch": "low", "pace": "slow", "tone": "warm", "accent": "scottish"}
    # Every starting point differs from every other in at least two of the main traits.
    traits = ("gender", "age", "pitch", "pace", "accent")
    described = [voice_design.describe(p["description"])["details"] for p in points]
    for i in range(len(described)):
        for j in range(i + 1, len(described)):
            differing = sum(described[i].get(t) != described[j].get(t) for t in traits)
            assert differing >= 2, (points[i]["id"], points[j]["id"])
    body = client.post("/voices/design/describe", json={"description": "hi"}).json()
    assert body["ok"] is False and "gender" in body["missing"]
