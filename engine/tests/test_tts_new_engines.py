"""Voicebox-parity TTS engines: Qwen CustomVoice, Qwen VoiceDesign, OmniVoice.

These engines are optional and heavy. On a machine without their libraries
they must be listed, report exactly why they are unavailable, and raise a
clear RuntimeError from synthesize instead of silently falling back.
"""

import pytest
from fastapi.testclient import TestClient

from notevoice_engine.app import app
from notevoice_engine.providers import tts

NEW_ENGINES = ["qwen-customvoice", "qwen-voicedesign", "omnivoice"]

client = TestClient(app)


@pytest.fixture()
def no_optional_libs(monkeypatch):
    """Pretend the optional model libraries are not installed."""
    monkeypatch.setattr(tts, "_module", lambda name: False)


def test_new_engines_appear_in_registry_and_catalog():
    registry = tts.registry()
    for name in NEW_ENGINES:
        assert name in registry
    catalog_names = [entry["name"] for entry in tts.catalog()]
    for name in NEW_ENGINES:
        assert name in catalog_names


def test_new_engines_appear_in_engine_listing_endpoint():
    response = client.get("/engines")
    assert response.status_code == 200
    names = [entry["name"] for entry in response.json()["tts"]]
    for name in NEW_ENGINES:
        assert name in names


def test_new_engines_report_unavailable_with_install_reason(no_optional_libs):
    for name in NEW_ENGINES:
        engine = tts.registry()[name]
        available, reason = engine.availability()
        assert available is False
        assert reason  # an exact, non-empty reason, not a bare failure
        assert "install" in reason
        info = engine.info()
        assert info.available is False
        assert info.reason == reason


def test_new_engines_synthesize_raises_instead_of_falling_back(no_optional_libs):
    for name in NEW_ENGINES:
        engine = tts.registry()[name]
        with pytest.raises(RuntimeError, match="unavailable"):
            engine.synthesize("Hello from NoteVoice.", voice="Ryan")


def test_omnivoice_description_flags_non_commercial_weights():
    engine = tts.registry()["omnivoice"]
    description = engine.description.lower()
    assert "cc-by-nc" in description
    assert "non-commercial" in description
    assert len(engine.languages) == 23
    catalog_entry = next(entry for entry in tts.catalog() if entry["name"] == "omnivoice")
    assert "cc-by-nc" in catalog_entry["description"].lower()


def test_qwen_customvoice_presets_are_the_preset_voices():
    presets = tts.presets()
    assert "Ryan" in presets["qwen-customvoice"]
    assert "Serena" in presets["qwen-customvoice"]
    assert len(presets["qwen-customvoice"]) == 9
