"""NoteVoice model hub: curated open-source models, offline-first.

Public surface used by the engine API:

* ``listing()`` — the catalogue with install state, licences and sizes
* ``downloader.manager`` — background, verified, resumable installs
* ``store.delete`` — remove a model's files (shared files are kept)
* ``policy`` — offline mode and download permission
* ``packs`` — export/import ``.nvpack`` files and scan folders (air-gapped transfer)
* ``runtime`` — the managed llama.cpp server for local LLMs
* ``system.check`` — machine check and starter tiers for first-run setup
"""

from __future__ import annotations

from . import catalog, downloader, packs, policy, runtime, store, system

__all__ = ["catalog", "downloader", "packs", "policy", "runtime", "store", "system", "listing", "summary"]


def listing(kind: str = "", query: str = "", installed_only: bool = False, include_all_piper: bool = True) -> dict:
    jobs = {job["model_id"]: job for job in downloader.manager.jobs() if job["state"] in {"queued", "running", "verifying"}}
    plat = catalog.host_platform()
    items = []
    q = query.strip().lower()
    for entry in catalog.entries():
        if kind and entry.kind != kind:
            continue
        if entry.kind == "runtime" and entry.platform != plat:
            continue
        if q and q not in f"{entry.id} {entry.name} {entry.description} {' '.join(entry.languages)} {' '.join(entry.tags)}".lower():
            continue
        current = store.state(entry)
        if installed_only and current["state"] not in {"installed", "manual"}:
            continue
        if not include_all_piper and entry.family == "piper" and not entry.recommended and current["state"] == "missing":
            continue
        data = entry.public()
        data.update(current)
        data["runtime_ready"] = _runtime_ready(entry)
        data["job"] = jobs.get(entry.id)
        items.append(data)
    return {"models": items, "count": len(items), "platform": plat, "policy": policy.status(), "disk": store.disk()}


def _runtime_ready(entry) -> dict:
    import importlib.util

    if entry.kind == "runtime":
        return {"ready": True, "missing": ""}
    if entry.kind == "llm":
        ok = bool(runtime.server_binary()) or importlib.util.find_spec("llama_cpp") is not None
        return {"ready": ok, "missing": "" if ok else f"llama-cpp-{catalog.host_platform()}"}
    if not entry.requires:
        return {"ready": True, "missing": ""}
    for module in entry.requires:
        try:
            if importlib.util.find_spec(module) is not None:
                return {"ready": True, "missing": ""}
        except (ImportError, ValueError):
            continue
    hint = f"pip install 'notevoice-engine[{entry.extra}]'" if entry.extra else f"pip install {entry.requires[0]}"
    return {"ready": False, "missing": hint}


def summary() -> dict:
    counts: dict[str, int] = {}
    for entry in store.installed_entries():
        counts[entry.kind] = counts.get(entry.kind, 0) + 1
    return {
        "installed": counts,
        "catalog_size": len(catalog.entries()),
        "policy": policy.status(),
        "disk": store.disk(),
        "llm": runtime.status(),
    }
