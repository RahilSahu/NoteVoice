"""Capability readiness: can Speech, Dictation, Transcription and Writing help run?

Each capability reports one state with the model it would use and, when it
cannot run, the exact fix (usually a model id to install from the hub). The
console shows these as banners and the first-run wizard uses them to decide
what to offer. States: ``ready``, ``demo`` (only the offline demo engine is
available), ``not_downloaded``, ``downloading``, ``needs_runtime``, ``offline``.
"""

from __future__ import annotations

from .config import settings
from .hub import catalog, downloader, policy, runtime, store
from .providers import llm, stt, tts


def _downloading(kind: str) -> dict | None:
    for job in downloader.manager.jobs():
        if job["state"] in {"queued", "running", "verifying"}:
            entry = catalog.find(job["model_id"])
            if entry and entry.kind == kind:
                return job
    return None


def _suggest(kind: str) -> str:
    preferred = {
        "tts": ["kokoro-82m-int8", "piper-en_US-lessac-medium"],
        "stt": ["whisper-cpp-base-en", "whisper-cpp-large-v3-turbo-q5_0", "parakeet-tdt-0.6b-v3"],
        "llm": ["qwen2.5-1.5b-instruct", "qwen3-4b"],
    }[kind]
    return preferred[0]


def speech(engine: str = "") -> dict:
    requested = engine or settings.default_tts_engine
    chosen, warning = tts.resolve(requested)
    job = _downloading("tts")
    if chosen is not None and chosen.name != "mock":
        return {"capability": "speech", "state": "ready", "engine": chosen.name, "detail": warning, "fix": None}
    entry = catalog.find(_suggest("tts"))
    if job:
        state = "downloading"
    elif not any(tts.registry()[name].availability()[0] for name in ("kokoro", "piper")) and entry and store.is_installed(entry):
        state = "needs_runtime"
    else:
        state = "demo" if settings.allow_mock else "not_downloaded"
    return {
        "capability": "speech",
        "state": state,
        "engine": "mock" if settings.allow_mock else "",
        "detail": tts.registry()["kokoro"].availability()[1],
        "fix": {"install": entry.id, "label": entry.name, "bytes": catalog.exact_size(entry)} if entry else None,
        "job": job,
    }


def transcription() -> dict:
    ok, reason = stt.ready()
    job = _downloading("stt")
    if ok:
        engines = [engine for engine in stt.registry().values() if engine.name != "mock" and engine.availability()[0]]
        models = engines[0].installed_models() if engines else []
        return {"capability": "transcription", "state": "ready", "engine": engines[0].name if engines else "",
                "model": models[0] if models else "", "detail": "", "fix": None}
    entry = catalog.find(_suggest("stt"))
    return {
        "capability": "transcription",
        "state": "downloading" if job else ("demo" if settings.allow_mock else "not_downloaded"),
        "engine": "mock" if settings.allow_mock else "",
        "detail": reason,
        "fix": {"install": entry.id, "label": entry.name, "bytes": catalog.exact_size(entry)} if entry else None,
        "job": job,
    }


def dictation() -> dict:
    base = transcription()
    return {**base, "capability": "dictation"}


def writing() -> dict:
    provider = llm.best_local()
    job = _downloading("llm")
    if provider != "local":
        chosen = runtime.resolve_model() if provider == "llamacpp" else None
        return {"capability": "writing", "state": "ready", "engine": provider,
                "model": chosen["id"] if chosen else "", "detail": "", "fix": None}
    ok, reason = runtime.availability()
    entry = catalog.find(_suggest("llm"))
    has_model = bool(runtime.installed_models())
    fix = None
    if has_model and not ok:
        runtime_entry = catalog.find(f"llama-cpp-{catalog.host_platform()}")
        if runtime_entry:
            fix = {"install": runtime_entry.id, "label": runtime_entry.name, "bytes": catalog.exact_size(runtime_entry)}
    elif entry:
        fix = {"install": entry.id, "label": entry.name, "bytes": catalog.exact_size(entry)}
    return {
        "capability": "writing",
        # The extractive summariser always works; an LLM makes it better.
        "state": "downloading" if job else ("needs_runtime" if has_model else "basic"),
        "engine": "local",
        "detail": reason,
        "fix": fix,
        "job": job,
    }


def report(tts_engine: str = "") -> dict:
    items = [speech(tts_engine), transcription(), dictation(), writing()]
    return {
        "capabilities": {item["capability"]: item for item in items},
        "all_ready": all(item["state"] == "ready" for item in items),
        "offline": policy.is_offline(),
    }
