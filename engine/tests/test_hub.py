"""Model hub: catalogue integrity, verified/resumable downloads, packs, offline mode, runtime."""

from __future__ import annotations

import hashlib
import io
import json
import os
import re
import sys
import tarfile
import threading
import time
import zipfile
from dataclasses import replace
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

from notevoice_engine.app import app
from notevoice_engine.config import settings
from notevoice_engine.hub import catalog, downloader, packs, policy, runtime, store
from notevoice_engine.hub.catalog import FileSpec, ModelEntry

client = TestClient(app)
FIXTURES = Path(__file__).parent / "fixtures"


# ------------------------------------------------------------------ catalogue --

def test_catalogue_ids_are_unique_and_pinned():
    entries = catalog.entries()
    ids = [entry.id for entry in entries]
    assert len(ids) == len(set(ids))
    assert len(entries) > 200  # 190 Piper voices plus the curated models
    for entry in entries:
        assert entry.license, entry.id
        assert entry.kind in {"stt", "tts", "llm", "runtime"}
        if entry.files:
            for spec in entry.files:
                assert spec.url.startswith(("{hf}/", "https://github.com/")), spec.url
                assert spec.size > 0
                assert re.fullmatch(r"[0-9a-f]{64}", spec.sha256) or re.fullmatch(r"[0-9a-f]{32}", spec.md5), entry.id
        else:
            assert entry.hf is not None, entry.id
            assert re.fullmatch(r"[0-9a-f]{40}", entry.hf.revision), entry.id
            # Every snapshot has per-file pins in the lockfile at the same revision.
            assert catalog.locked_files(entry), f"{entry.id} missing from snapshots.lock.json"


def test_non_commercial_models_are_never_recommended():
    for entry in catalog.entries():
        if entry.commercial is False:
            assert not entry.recommended, entry.id
            assert "non-commercial" in (entry.description + entry.name).lower()


def test_every_runtime_platform_has_one_recommended_build():
    plats = {entry.platform for entry in catalog.entries() if entry.kind == "runtime"}
    assert {"linux-x86_64", "macos-arm64", "windows-x86_64"} <= plats
    for plat in plats:
        recommended = [e for e in catalog.entries() if e.kind == "runtime" and e.platform == plat and e.recommended]
        assert len(recommended) == 1, plat


def test_piper_catalogue_covers_indian_languages():
    families = {entry.languages[0] for entry in catalog.entries() if entry.family == "piper"}
    assert {"hi", "ta", "te", "bn", "ml", "mr", "gu", "kn", "ur", "ne"} <= families


def test_catalog_endpoint_filters_and_reports_state():
    body = client.get("/hub/catalog", params={"kind": "llm"}).json()
    assert body["count"] >= 5
    assert all(item["kind"] == "llm" for item in body["models"])
    first = body["models"][0]
    assert first["state"] == "missing"
    assert first["pinned"] is True
    assert "license" in first and "size_bytes" in first and "job" in first
    runtimes = client.get("/hub/catalog", params={"kind": "runtime"}).json()["models"]
    assert all(item["platform"] == catalog.host_platform() for item in runtimes)
    hindi = client.get("/hub/catalog", params={"q": "hindi"}).json()["models"]
    assert any(item["family"] == "piper" for item in hindi)


# ---------------------------------------------------------------- test server --

class _Files:
    blobs: dict[str, bytes] = {}
    supports_range = True
    drop_after: int | None = None
    redirect_to: str = ""
    seen_auth: list[tuple[str, str | None]] = []
    delay: float = 0.0


class _Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):  # noqa: N802
        _Files.seen_auth.append((self.path, self.headers.get("Authorization")))
        if self.path.startswith("/redirect/"):
            self.send_response(302)
            self.send_header("Location", _Files.redirect_to + self.path[len("/redirect"):])
            self.end_headers()
            return
        data = _Files.blobs.get(self.path)
        if data is None:
            self.send_response(404)
            self.end_headers()
            return
        start = 0
        rng = self.headers.get("Range")
        if rng and _Files.supports_range:
            start = int(rng.split("=")[1].split("-")[0])
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{len(data) - 1}/{len(data)}")
        else:
            self.send_response(200)
        body = data[start:]
        limit = _Files.drop_after
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if limit is not None:
            _Files.drop_after = None
            self.wfile.write(body[:limit])
            self.wfile.flush()
            self.connection.shutdown(2)
            return
        for offset in range(0, len(body), 65536):
            if _Files.delay:
                time.sleep(_Files.delay)
            try:
                self.wfile.write(body[offset:offset + 65536])
            except (BrokenPipeError, ConnectionResetError):
                return


@pytest.fixture()
def server():
    httpd = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
    thread = threading.Thread(target=httpd.serve_forever, daemon=True)
    thread.start()
    _Files.blobs = {}
    _Files.supports_range = True
    _Files.drop_after = None
    _Files.seen_auth = []
    _Files.delay = 0.0
    yield f"http://127.0.0.1:{httpd.server_address[1]}"
    httpd.shutdown()


@pytest.fixture()
def models_dir(tmp_path, monkeypatch):
    monkeypatch.setattr(settings, "models_dir", tmp_path / "models")
    monkeypatch.setattr(settings, "data_dir", tmp_path / "data")
    monkeypatch.delenv("NOTEVOICE_OFFLINE", raising=False)
    monkeypatch.delenv("NOTEVOICE_ALLOW_MODEL_DOWNLOAD", raising=False)
    return tmp_path / "models"


def _entry(model_id: str, files: tuple[FileSpec, ...], kind: str = "tts", **extra) -> ModelEntry:
    return ModelEntry(
        id=model_id, name=model_id, kind=kind, family="test", engine="test", description="test entry",
        license="MIT", commercial=True, size_bytes=sum(f.size for f in files), files=files, **extra,
    )


def _use_entries(monkeypatch, *entries: ModelEntry) -> None:
    table = {entry.id: entry for entry in entries}
    monkeypatch.setattr(catalog, "find", lambda model_id: table.get(model_id))
    monkeypatch.setattr(catalog, "entries", lambda: tuple(entries))


def _blob(n: int, seed: int = 1) -> bytes:
    return (hashlib.sha256(str(seed).encode()).digest() * (n // 32 + 1))[:n]


def _spec(base: str, name: str, data: bytes, path: str = "", **extra) -> FileSpec:
    _Files.blobs[f"/{name}"] = data
    return FileSpec(url=f"{base}/{name}", path=path or f"test/{name}", size=len(data),
                    sha256=hashlib.sha256(data).hexdigest(), **extra)


def _run(model_id: str) -> downloader.Job:
    manager = downloader.DownloadManager(workers=1)
    job = manager.submit(model_id)
    return manager.wait(job.id, timeout=30)


# ------------------------------------------------------------------ downloads --

def test_verified_download_writes_manifest(server, models_dir, monkeypatch):
    data = _blob(300_000)
    entry = _entry("verified", (_spec(server, "a.bin", data),))
    _use_entries(monkeypatch, entry)
    job = _run("verified")
    assert job.state == "done", job.error
    assert (models_dir / "test/a.bin").read_bytes() == data
    assert store.state(entry)["state"] == "installed"
    manifest = store.read_manifest("verified")
    assert manifest["files"][0]["sha256"] == hashlib.sha256(data).hexdigest()
    assert job.public()["percent"] == 100.0


def test_checksum_mismatch_is_rejected_and_partial_removed(server, models_dir, monkeypatch):
    data = _blob(50_000)
    spec = _spec(server, "bad.bin", data)
    _Files.blobs["/bad.bin"] = b"X" + data[1:]  # same size, different bytes: tampered
    entry = _entry("tampered", (spec,))
    _use_entries(monkeypatch, entry)
    job = _run("tampered")
    assert job.state == "failed"
    assert "SHA-256 mismatch" in job.error
    assert not (models_dir / "test/bad.bin").exists()
    assert not (models_dir / "test/bad.bin.part").exists()
    assert store.state(entry)["state"] == "missing"


def test_interrupted_download_resumes_with_range(server, models_dir, monkeypatch):
    data = _blob(400_000, seed=7)
    entry = _entry("resume", (_spec(server, "r.bin", data),))
    _use_entries(monkeypatch, entry)
    import types

    monkeypatch.setattr(downloader, "time", types.SimpleNamespace(time=time.time, sleep=lambda s: None))
    _Files.drop_after = 120_000
    job = _run("resume")
    assert job.state == "done", job.error
    assert (models_dir / "test/r.bin").read_bytes() == data
    ranges = [path for path, _ in _Files.seen_auth if path == "/r.bin"]
    assert len(ranges) == 2  # first attempt dropped, second resumed


def test_server_without_range_support_restarts_cleanly(server, models_dir, monkeypatch):
    data = _blob(200_000, seed=3)
    entry = _entry("norange", (_spec(server, "n.bin", data),))
    _use_entries(monkeypatch, entry)
    part = models_dir / "test/n.bin.part"
    part.parent.mkdir(parents=True)
    part.write_bytes(b"garbage-prefix")
    _Files.supports_range = False
    job = _run("norange")
    assert job.state == "done", job.error
    assert (models_dir / "test/n.bin").read_bytes() == data


def test_md5_pins_are_checked(server, models_dir, monkeypatch):
    data = _blob(10_000, seed=9)
    _Files.blobs["/voice.onnx"] = data
    good = FileSpec(url=f"{server}/voice.onnx", path="piper/v.onnx", size=len(data), md5=hashlib.md5(data).hexdigest())
    bad = replace(good, md5="0" * 32, path="piper/w.onnx")
    _use_entries(monkeypatch, _entry("md5-good", (good,)), _entry("md5-bad", (bad,)))
    assert _run("md5-good").state == "done"
    failed = _run("md5-bad")
    assert failed.state == "failed" and "MD5 mismatch" in failed.error


def test_cancel_stops_a_running_download(server, models_dir, monkeypatch):
    data = _blob(2_000_000, seed=5)
    entry = _entry("cancel", (_spec(server, "c.bin", data),))
    _use_entries(monkeypatch, entry)
    _Files.delay = 0.02
    manager = downloader.DownloadManager(workers=1)
    job = manager.submit("cancel")
    deadline = time.time() + 10
    while job.bytes_done == 0 and time.time() < deadline:
        time.sleep(0.02)
    manager.cancel(job.id)
    manager.wait(job.id, timeout=10)
    assert job.state == "cancelled"
    assert not (models_dir / "test/c.bin").exists()


def test_duplicate_submit_returns_the_running_job(server, models_dir, monkeypatch):
    data = _blob(1_000_000, seed=11)
    entry = _entry("dupe", (_spec(server, "d.bin", data),))
    _use_entries(monkeypatch, entry)
    _Files.delay = 0.01
    manager = downloader.DownloadManager(workers=1)
    first = manager.submit("dupe")
    second = manager.submit("dupe")
    assert first.id == second.id
    manager.cancel(first.id)
    manager.wait(first.id)


def test_disk_space_is_checked_before_downloading(server, models_dir, monkeypatch):
    data = _blob(1000)
    entry = _entry("huge", (replace(_spec(server, "h.bin", data), size=10**15),))
    _use_entries(monkeypatch, entry)
    job = _run("huge")
    assert job.state == "failed" and "not enough disk space" in job.error


def test_token_is_not_forwarded_across_hosts(server, models_dir, monkeypatch):
    data = _blob(5000, seed=2)
    _Files.blobs["/f.bin"] = data
    other = server.replace("127.0.0.1", "localhost")  # same server, different host name
    _Files.redirect_to = other
    monkeypatch.setenv("NOTEVOICE_HF_ENDPOINT", server)
    monkeypatch.setenv("NOTEVOICE_HF_TOKEN", "hf_secret")
    spec = FileSpec(url=f"{server}/redirect/f.bin", path="t/f.bin", size=len(data),
                    sha256=hashlib.sha256(data).hexdigest())
    _use_entries(monkeypatch, _entry("redir", (spec,)))
    job = _run("redir")
    assert job.state == "done", job.error
    auth = dict(_Files.seen_auth)
    assert auth["/redirect/f.bin"] == "Bearer hf_secret"  # sent to the hub host
    assert auth["/f.bin"] is None  # dropped on the cross-host redirect


def test_hf_placeholder_uses_configured_mirror(monkeypatch):
    monkeypatch.setenv("NOTEVOICE_HF_ENDPOINT", "https://hf-mirror.example/")
    entry = catalog.find("whisper-cpp-tiny-q5_1")
    planned = downloader.plan(entry)
    assert planned[0].url.startswith("https://hf-mirror.example/ggerganov/whisper.cpp/resolve/")


def test_snapshot_plan_uses_the_lockfile_without_network(monkeypatch):
    monkeypatch.setattr(downloader, "_hf_tree", lambda *a: pytest.fail("lockfile should be used"))
    entry = catalog.find("parakeet-tdt-0.6b-v3")
    planned = downloader.plan(entry)
    names = {Path(item.path).name for item in planned}
    assert names == {"encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "nemo128.onnx", "vocab.txt", "config.json"}
    assert all(item.sha256 or item.git_sha1 for item in planned)


# ---------------------------------------------------------- archives & store --

def test_safe_extract_rejects_path_traversal(tmp_path):
    archive = tmp_path / "evil.zip"
    with zipfile.ZipFile(archive, "w") as bundle:
        bundle.writestr("../../escape.txt", "x")
    with pytest.raises(downloader.DownloadError, match="escapes"):
        downloader._safe_extract(archive, tmp_path / "out", "zip")
    assert not (tmp_path.parent / "escape.txt").exists()


def test_safe_extract_rejects_links_out_of_target(tmp_path):
    archive = tmp_path / "evil.tar.gz"
    with tarfile.open(archive, "w:gz") as bundle:
        info = tarfile.TarInfo("lib/libx.so")
        info.type = tarfile.SYMTYPE
        info.linkname = "/etc/passwd"
        bundle.addfile(info)
    with pytest.raises(downloader.DownloadError, match="escapes"):
        downloader._safe_extract(archive, tmp_path / "out", "tar.gz")


def test_runtime_archive_is_unpacked_and_executable(server, models_dir, monkeypatch):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as bundle:
        payload = b"#!/bin/sh\necho llama\n"
        info = tarfile.TarInfo("build/bin/llama-server")
        info.size = len(payload)
        info.mode = 0o755
        bundle.addfile(info, io.BytesIO(payload))
        link = tarfile.TarInfo("build/bin/libggml.so")
        link.type = tarfile.SYMTYPE
        link.linkname = "llama-server"
        bundle.addfile(link)
    spec = _spec(server, "rt.tar.gz", buffer.getvalue(), path="runtime/llama.cpp/test/rt.tar.gz", extract="tar.gz")
    _use_entries(monkeypatch, _entry("rt", (spec,), kind="runtime"))
    job = _run("rt")
    assert job.state == "done", job.error
    binary = models_dir / "runtime/llama.cpp/test/build/bin/llama-server"
    assert binary.is_file() and os.access(binary, os.X_OK)
    assert not (models_dir / "runtime/llama.cpp/test/rt.tar.gz").exists()


def test_delete_keeps_files_shared_with_another_model(server, models_dir, monkeypatch):
    shared = _blob(1000, seed=21)
    one = _spec(server, "one.bin", _blob(1000, seed=22))
    two = _spec(server, "two.bin", _blob(1000, seed=23))
    common = _spec(server, "voices.bin", shared)
    a = _entry("model-a", (one, common))
    b = _entry("model-b", (two, common))
    _use_entries(monkeypatch, a, b)
    assert _run("model-a").state == "done"
    assert _run("model-b").state == "done"
    result = store.delete(a)
    assert not (models_dir / "test/one.bin").exists()
    assert (models_dir / "test/voices.bin").exists()  # still used by model-b
    assert result["freed_bytes"] == 1000
    assert store.state(b)["state"] == "installed"


def test_safe_join_refuses_escapes(models_dir):
    with pytest.raises(ValueError):
        store.safe_join("../outside.bin")


# ---------------------------------------------------------------------- packs --

def test_pack_round_trip_and_tamper_detection(server, models_dir, tmp_path, monkeypatch):
    data = _blob(80_000, seed=31)
    entry = _entry("packable", (_spec(server, "p.bin", data),))
    _use_entries(monkeypatch, entry)
    assert _run("packable").state == "done"
    exported = packs.export_pack(["packable"])
    assert exported["files"] == 1 and Path(exported["path"]).exists()

    store.delete(entry)
    assert store.state(entry)["state"] == "missing"
    imported = packs.import_pack(exported["path"])
    assert imported["imported"] == ["packable"]
    assert (models_dir / "test/p.bin").read_bytes() == data

    # A pack whose file was modified (manifest updated to match) is still refused,
    # because the catalogue pins the original bytes.
    store.delete(entry)
    evil = tmp_path / "evil.nvpack"
    bad = b"Y" + data[1:]
    header = {"format": 1, "models": [{"id": "packable"}],
              "files": [{"model": "packable", "path": "test/p.bin", "size": len(bad),
                         "sha256": hashlib.sha256(bad).hexdigest()}]}
    with tarfile.open(evil, "w") as bundle:
        raw = json.dumps(header).encode()
        info = tarfile.TarInfo("notevoice-pack.json")
        info.size = len(raw)
        bundle.addfile(info, io.BytesIO(raw))
        info = tarfile.TarInfo("models/test/p.bin")
        info.size = len(bad)
        bundle.addfile(info, io.BytesIO(bad))
    with pytest.raises(packs.PackError, match="pinned"):
        packs.import_pack(str(evil))
    assert not (models_dir / "test/p.bin").exists()


def test_pack_cannot_add_unpinned_files(server, models_dir, tmp_path, monkeypatch):
    entry = _entry("strict", (_spec(server, "s.bin", _blob(100, seed=4)),))
    _use_entries(monkeypatch, entry)
    sneaky = b"import os; os.system('id')"
    header = {"format": 1, "models": [{"id": "strict"}],
              "files": [{"model": "strict", "path": "test/extra.pt", "size": len(sneaky),
                         "sha256": hashlib.sha256(sneaky).hexdigest()}]}
    evil = tmp_path / "extra.nvpack"
    with tarfile.open(evil, "w") as bundle:
        raw = json.dumps(header).encode()
        info = tarfile.TarInfo("notevoice-pack.json")
        info.size = len(raw)
        bundle.addfile(info, io.BytesIO(raw))
        info = tarfile.TarInfo("models/test/extra.pt")
        info.size = len(sneaky)
        bundle.addfile(info, io.BytesIO(sneaky))
    with pytest.raises(packs.PackError, match="not part of the pinned"):
        packs.import_pack(str(evil))


def test_runtime_entries_cannot_be_packed(monkeypatch, models_dir):
    with pytest.raises(packs.PackError, match="runtime"):
        packs.export_pack([f"llama-cpp-{catalog.host_platform()}"])


def test_scan_folder_recognises_files_by_hash(server, models_dir, tmp_path, monkeypatch):
    data = _blob(4096, seed=41)
    entry = _entry("scanme", (_spec(server, "k.onnx", data, path="kokoro/k.onnx"),))
    _use_entries(monkeypatch, entry)
    usb = tmp_path / "usb"
    usb.mkdir()
    (usb / "renamed-download.onnx").write_bytes(data)
    (usb / "unrelated.bin").write_bytes(_blob(4096, seed=42))  # same size, wrong hash
    preview = packs.scan_folder(str(usb))
    assert [m["model"] for m in preview["matches"]] == ["scanme"]
    assert not (models_dir / "kokoro/k.onnx").exists()
    applied = packs.scan_folder(str(usb), apply=True)
    assert applied["installed"] == ["scanme"]
    assert store.state(entry)["state"] == "installed"


# ---------------------------------------------------------------- offline mode --

def test_offline_mode_blocks_downloads_and_sets_hf_env(models_dir, monkeypatch):
    for name in ("HF_HUB_OFFLINE", "TRANSFORMERS_OFFLINE"):
        monkeypatch.delenv(name, raising=False)
    state = client.post("/hub/policy", json={"offline": True}).json()
    assert state["offline"] is True and state["downloads_allowed"] is False
    assert os.environ.get("HF_HUB_OFFLINE") == "1"
    refused = client.post("/hub/install", json={"id": "whisper-cpp-tiny-q5_1"})
    assert refused.status_code == 403
    assert "offline mode is on" in refused.json()["detail"]
    client.post("/hub/policy", json={"offline": False})
    assert "HF_HUB_OFFLINE" not in os.environ


def test_offline_lock_from_environment(models_dir, monkeypatch):
    monkeypatch.setenv("NOTEVOICE_OFFLINE", "1")
    assert policy.is_offline()
    response = client.post("/hub/policy", json={"offline": False})
    assert response.status_code == 409
    assert "locked" in response.json()["detail"]


def test_cloud_llm_provider_is_refused_offline(models_dir, monkeypatch):
    from notevoice_engine.providers import llm

    monkeypatch.setenv("NOTEVOICE_OFFLINE", "1")
    ok, reason = llm.provider_ready("anthropic", llm.Credentials(api_key="sk-test"))
    assert not ok and "offline" in reason
    with pytest.raises(policy.OfflineError):
        llm.chat_messages([{"role": "user", "content": "hi"}], "groq", creds=llm.Credentials(api_key="x"))


# -------------------------------------------------------------------- runtime --

@pytest.mark.skipif(sys.platform == "win32", reason="shebang fixture")
def test_llama_runtime_starts_on_loopback_and_strips_reasoning(models_dir, monkeypatch):
    gguf = models_dir / "llm" / "tiny-test.gguf"
    gguf.parent.mkdir(parents=True)
    gguf.write_bytes(b"GGUF")
    monkeypatch.setenv("NOTEVOICE_LLAMA_SERVER", str(FIXTURES / "fake_llama_server.py"))
    monkeypatch.setenv("NOTEVOICE_LLM_START_TIMEOUT", "20")
    assert runtime.availability() == (True, "")
    try:
        text, model = runtime.chat([{"role": "user", "content": "Priya sends the report Friday."}])
        assert model == "tiny-test"
        assert text.startswith("## Overview") and "<think>" not in text
        assert "thinking was not disabled" not in text
        status = runtime.status()
        assert status["server"]["running"] and status["server"]["model"] == "tiny-test.gguf"

        from notevoice_engine.providers import llm

        summary = llm.summarize("[00:01] Priya: I will send the report by Friday.", provider="llamacpp")
        assert summary.provider == "llamacpp"
        assert "Fake model summary" in summary.content_md
        assert "Priya" in summary.content_md  # grounded action items are kept
    finally:
        assert "llama-server" in runtime.unload()
    assert not runtime.status()["server"]["running"]


def test_llm_availability_explains_what_is_missing(models_dir, monkeypatch):
    monkeypatch.delenv("NOTEVOICE_LLAMA_SERVER", raising=False)
    monkeypatch.setattr(runtime, "server_binary", lambda: None)
    monkeypatch.setattr(runtime, "_module", lambda name: False)
    ok, reason = runtime.availability()
    assert not ok and "download one" in reason
    (models_dir / "llm").mkdir(parents=True)
    (models_dir / "llm" / "x.gguf").write_bytes(b"GGUF")
    ok, reason = runtime.availability()
    assert not ok and "llama.cpp server" in reason


# ------------------------------------------------------------ readiness/system --

def test_readiness_reports_each_capability_with_a_fix(models_dir):
    body = client.get("/readiness").json()
    caps = body["capabilities"]
    assert set(caps) == {"speech", "transcription", "dictation", "writing"}
    assert caps["speech"]["state"] in {"ready", "demo", "not_downloaded", "needs_runtime"}
    if caps["speech"]["state"] != "ready":
        assert caps["speech"]["fix"]["install"] == "kokoro-82m-int8"
    assert caps["writing"]["state"] in {"ready", "basic", "needs_runtime"}


def test_system_check_offers_three_commercial_tiers(models_dir):
    body = client.get("/hub/system").json()
    assert body["ram_mb"] >= 0 and body["cpu_cores"] >= 1
    assert set(body["tiers"]) == {"light", "balanced", "best"}
    assert body["recommended_tier"] in body["tiers"]
    for tier in body["tiers"].values():
        for model_id in tier["models"]:
            entry = catalog.find(model_id)
            assert entry is not None, model_id
            assert entry.commercial is True
    assert body["model_host_reachable"] is None  # never probed unless asked
