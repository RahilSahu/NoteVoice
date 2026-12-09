"""What is installed: verified manifests, manual installs and safe deletion."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import time
from pathlib import Path

from ..config import settings
from . import catalog
from .catalog import ModelEntry


def models_dir() -> Path:
    return settings.models_dir


def hub_dir() -> Path:
    return models_dir() / ".hub"


def manifest_path(model_id: str) -> Path:
    return hub_dir() / "installed" / f"{model_id}.json"


def safe_join(relative: str) -> Path:
    """Resolve a relative path inside the models dir; refuse anything that escapes it."""
    base = models_dir().resolve()
    candidate = (base / relative).resolve()
    if candidate != base and base not in candidate.parents:
        raise ValueError(f"path escapes the models directory: {relative}")
    return candidate


def read_manifest(model_id: str) -> dict | None:
    try:
        return json.loads(manifest_path(model_id).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def write_manifest(entry: ModelEntry, files: list[dict], source: str, revision: str = "") -> dict:
    manifest = {
        "id": entry.id,
        "name": entry.name,
        "kind": entry.kind,
        "engine": entry.engine,
        "alias": entry.alias,
        "installed_at": int(time.time()),
        "source": source,
        "revision": revision,
        "files": files,
    }
    path = manifest_path(entry.id)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    tmp.replace(path)
    return manifest


def _detected(entry: ModelEntry) -> list[Path]:
    found: list[Path] = []
    base = models_dir()
    if not base.exists():
        return found
    for pattern in entry.detect:
        found.extend(path for path in base.glob(pattern) if path.is_file())
    return found


def state(entry: ModelEntry) -> dict:
    """installed | manual | partial | missing, plus where and how big."""
    manifest = read_manifest(entry.id)
    if manifest:
        files = manifest.get("files", [])
        present = []
        for item in files:
            try:
                path = safe_join(item["path"])
            except ValueError:
                continue
            if path.is_file() and (not item.get("size") or path.stat().st_size == item["size"]):
                present.append(item)
        if files and len(present) == len(files):
            return {
                "state": "installed",
                "verified": True,
                "size_on_disk": sum(int(item.get("size") or 0) for item in files),
                "installed_at": manifest.get("installed_at"),
                "path": str(safe_join(entry.dest)) if entry.dest else str(models_dir()),
            }
        return {"state": "partial", "verified": False, "size_on_disk": 0, "path": ""}
    detected = _detected(entry)
    if detected:
        return {
            "state": "manual",
            "verified": False,
            "size_on_disk": sum(path.stat().st_size for path in detected),
            "path": str(detected[0].parent),
        }
    if entry.dest:
        try:
            dest = safe_join(entry.dest)
        except ValueError:
            dest = None
        if dest and dest.exists() and any(dest.rglob("*.part")):
            return {"state": "partial", "verified": False, "size_on_disk": 0, "path": str(dest)}
    return {"state": "missing", "verified": False, "size_on_disk": 0, "path": ""}


def is_installed(entry: ModelEntry) -> bool:
    return state(entry)["state"] in {"installed", "manual"}


def installed_entries(kind: str | None = None, engine: str | None = None) -> list[ModelEntry]:
    result = []
    for entry in catalog.entries():
        if kind and entry.kind != kind:
            continue
        if engine and entry.engine != engine:
            continue
        if not catalog.for_platform(entry):
            continue
        if is_installed(entry):
            result.append(entry)
    return result


def installed_path(entry: ModelEntry, suffix: str = "") -> Path | None:
    """First on-disk file of an installed entry ending with ``suffix``."""
    manifest = read_manifest(entry.id)
    candidates: list[Path] = []
    if manifest:
        for item in manifest.get("files", []):
            try:
                candidates.append(safe_join(item["path"]))
            except ValueError:
                continue
    candidates.extend(_detected(entry))
    for path in candidates:
        if path.is_file() and str(path).endswith(suffix):
            return path
    return None


def _referenced_elsewhere(model_id: str) -> set[Path]:
    keep: set[Path] = set()
    folder = hub_dir() / "installed"
    if not folder.exists():
        return keep
    for manifest_file in folder.glob("*.json"):
        if manifest_file.stem == model_id:
            continue
        try:
            data = json.loads(manifest_file.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        for item in data.get("files", []):
            try:
                keep.add(safe_join(item["path"]))
            except ValueError:
                continue
    return keep


def delete(entry: ModelEntry) -> dict:
    manifest = read_manifest(entry.id)
    keep = _referenced_elsewhere(entry.id)
    removed: list[str] = []
    freed = 0
    paths: list[Path] = []
    if manifest:
        for item in manifest.get("files", []):
            try:
                paths.append(safe_join(item["path"]))
            except ValueError:
                continue
    else:
        paths.extend(_detected(entry))
    for path in paths:
        if path in keep or not path.is_file():
            continue
        freed += path.stat().st_size
        path.unlink()
        removed.append(str(path))
    # Leftover partial downloads for this entry.
    if entry.dest:
        try:
            dest = safe_join(entry.dest)
        except ValueError:
            dest = None
        if dest and dest.exists() and dest != models_dir().resolve():
            for part in dest.rglob("*.part"):
                freed += part.stat().st_size
                part.unlink()
            _prune_empty(dest)
    try:
        manifest_path(entry.id).unlink()
    except FileNotFoundError:
        pass
    return {"id": entry.id, "removed": removed, "freed_bytes": freed}


def _prune_empty(folder: Path) -> None:
    base = models_dir().resolve()
    for path in sorted(folder.rglob("*"), key=lambda p: len(p.parts), reverse=True):
        if path.is_dir():
            try:
                path.rmdir()
            except OSError:
                pass
    current = folder
    while current != base and base in current.parents:
        try:
            current.rmdir()
        except OSError:
            break
        current = current.parent


def file_digest(path: Path, algorithm: str = "sha256", chunk: int = 4 * 1024 * 1024) -> str:
    digest = hashlib.new(algorithm)
    with open(path, "rb") as handle:
        while True:
            block = handle.read(chunk)
            if not block:
                break
            digest.update(block)
    return digest.hexdigest()


def git_blob_sha1(path: Path) -> str:
    """The git object id of a file (how the Hub identifies non-LFS files)."""
    size = path.stat().st_size
    digest = hashlib.sha1(f"blob {size}\0".encode())  # noqa: S324 - git object id, not security
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(4 * 1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def disk() -> dict:
    base = models_dir()
    probe = base if base.exists() else Path.home()
    usage = shutil.disk_usage(probe)
    total = 0
    if base.exists():
        for root, _dirs, files in os.walk(base):
            for name in files:
                try:
                    total += (Path(root) / name).stat().st_size
                except OSError:
                    continue
    return {
        "models_dir": str(base),
        "models_bytes": total,
        "disk_total_bytes": usage.total,
        "disk_free_bytes": usage.free,
    }
