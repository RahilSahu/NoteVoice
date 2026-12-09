"""Hardening checks: engine authentication and upload ceilings."""

import pytest
from fastapi.testclient import TestClient

from notevoice_engine.app import app
from notevoice_engine.config import settings


@pytest.fixture()
def client():
    return TestClient(app)


def test_token_is_required_when_configured(client, monkeypatch):
    monkeypatch.setattr(settings, "token", "engine-secret")
    assert client.get("/engines").status_code == 401
    assert client.get("/engines", headers={"x-notevoice-token": "wrong"}).status_code == 401
    assert client.get("/engines", headers={"x-notevoice-token": "engine-secret"}).status_code == 200
    # The health probe stays open so supervisors can check liveness.
    assert client.get("/health").status_code == 200


def test_oversized_upload_is_refused(client, monkeypatch):
    monkeypatch.setattr(settings, "max_upload_mb", 1)
    payload = b"0" * (2 * 1024 * 1024)
    response = client.post(
        "/stt",
        files={"audio": ("big.wav", payload, "audio/wav")},
    )
    assert response.status_code == 413
    assert "limit" in response.json()["detail"]


def test_tokenless_engine_refuses_rebound_hosts_and_cross_site_pages(client):
    from notevoice_engine.app import host_allowed

    for good in ["127.0.0.1:17494", "localhost", "[::1]:17494", "testserver"]:
        assert host_allowed(good), good
    for bad in ["attacker.example:17494", "localhost.attacker.example", "127.0.0.1:x", "[::1]x", ""]:
        assert not host_allowed(bad), bad

    c = client
    assert c.get("/health", headers={"host": "attacker.example:17494"}).status_code == 403
    assert c.post(
        "/chunk", json={"text": "hi"}, headers={"origin": "https://attacker.example"}
    ).status_code == 403
    assert c.get("/health", headers={"host": "127.0.0.1:17494"}).status_code == 200
