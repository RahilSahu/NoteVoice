"""Legacy model-management surface (``GET /models``), backed by the model hub.

Kept so existing API clients keep working; new clients should use the
``/hub/*`` endpoints, which add licences, tiers, jobs, packs and offline mode.
"""

from __future__ import annotations

from . import hub
from .providers import stt, tts


def inventory() -> dict:
    listing = hub.listing(include_all_piper=False)
    models = []
    for item in listing["models"]:
        models.append(
            {
                "name": item["id"],
                "kind": item["kind"],
                "note": item["description"],
                "installed": item["state"] in {"installed", "manual"},
                "state": item["state"],
                "files": [item["path"]] if item.get("path") else [],
                "size_bytes": item["size_bytes"],
                "downloadable": listing["policy"]["downloads_allowed"],
                "install_hint": item["runtime_ready"]["missing"] or "install from Settings → Models",
                "licence": item["license"],
                "commercial": item["commercial"],
                "env": "",
            }
        )
    return {
        "models_dir": listing["disk"]["models_dir"],
        "download_allowed": listing["policy"]["downloads_allowed"],
        "offline": listing["policy"]["offline"],
        "models": models,
        "disk": disk_usage(),
    }


def disk_usage() -> dict:
    info = hub.store.disk()
    return {
        "models_bytes": info["models_bytes"],
        "disk_total_bytes": info["disk_total_bytes"],
        "disk_free_bytes": info["disk_free_bytes"],
    }


def unload(name: str) -> dict:
    """Frees cached weights (and the local LLM server) without deleting any file."""
    entry = hub.catalog.find(name)
    kind = entry.kind if entry else ""
    engine = entry.engine if entry else name
    freed: list[str] = []
    if kind == "stt" or name in {"whisper", "whisper-base", "whisper-large", "faster-whisper", "parakeet",
                                  "whisper-cpp", "parakeet-tdt-0.6b-v3"}:
        freed += stt.unload_all()
    elif kind == "tts" or engine in tts.registry():
        target = tts.registry().get(engine)
        if target is not None and target.unload():
            freed.append(target.name)
    elif kind in {"llm", "runtime"} or engine == "llamacpp":
        freed += hub.runtime.unload()
    else:
        freed += stt.unload_all() + tts.unload_all() + hub.runtime.unload()
    return {"name": name, "unloaded": freed, "files_kept": True, "disk": disk_usage()}
