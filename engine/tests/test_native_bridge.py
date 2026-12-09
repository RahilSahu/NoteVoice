"""Tests for the ctypes bridge to the C++ audio core.

The loader has to find different artefacts per platform (`.so`, `.dylib` and —
on Windows — a DLL inside the CMake build directory or on `PATH`), so the
candidate list and the failure reporting are worth pinning down.
"""

from pathlib import Path

from notevoice_engine import native


def test_candidates_cover_every_platform_artefact():
    names = {path.name for path in native._candidate_paths()}
    assert "libnotevoice_audio.so" in names
    assert "libnotevoice_audio.dylib" in names
    assert "notevoice_audio.dll" in names


def test_windows_multi_config_build_directories_are_searched():
    paths = native._candidate_paths()
    assert any(path.parent.name == "Release" for path in paths)
    assert any(path.parent.name == "Debug" for path in paths)


def test_override_is_tried_first(monkeypatch):
    override = "/opt/notevoice/libnotevoice_audio.so"
    monkeypatch.setenv("NOTEVOICE_NATIVE_LIB", override)
    assert native._candidate_paths()[0] == Path(override)


def test_blank_override_is_ignored(monkeypatch):
    monkeypatch.setenv("NOTEVOICE_NATIVE_LIB", "   ")
    first = native._candidate_paths()[0]
    assert first.name in {"libnotevoice_audio.so", "libnotevoice_audio.dylib", "notevoice_audio.dll"}


def test_load_reports_a_reason_when_the_library_is_missing(monkeypatch):
    # A missing library must not raise: the engine falls back to NumPy and
    # reports `native: false` with the reason preserved.
    monkeypatch.setattr(native, "_LIB", None)
    monkeypatch.setattr(native, "_LOAD_ERROR", None)
    monkeypatch.setattr(native, "_candidate_paths", lambda: [Path("/nonexistent/libnotevoice_audio.so")])
    assert native.load() is None
    assert native.available() is False
    assert native.last_error(), "a missing library must explain itself"


def test_version_is_reported_when_the_core_is_built():
    lib = native.load()
    if lib is None:
        assert native.last_error(), "a missing library must explain itself"
        return
    assert native.version() == "0.1.0"
