"""Model packs: move installed models to an air-gapped machine.

A pack is a plain tar file (``.nvpack``) with ``notevoice-pack.json`` first,
then every file of the chosen models under ``models/``. Import verifies each
file's SHA-256 against the pack manifest *and* against the catalogue's pinned
hash when the catalogue knows one, so a pack cannot smuggle in a modified
model under a trusted name.

``scan_folder`` is the other offline path: point it at a folder (a USB stick,
Downloads) and it recognises catalogue files by size and hash and copies them
into place.
"""

from __future__ import annotations

import json
import os
import shutil
import tarfile
import time
from pathlib import Path

from ..config import settings
from . import catalog, store

PACK_FORMAT = 1
MANIFEST = "notevoice-pack.json"


class PackError(ValueError):
    pass


def packs_dir() -> Path:
    return settings.data_dir / "hub" / "packs"


def export_pack(model_ids: list[str], destination: str = "") -> dict:
    if not model_ids:
        raise PackError("choose at least one installed model")
    models = []
    for model_id in model_ids:
        entry = catalog.find(model_id)
        if entry is None:
            raise PackError(f"unknown model: {model_id}")
        if entry.kind == "runtime":
            raise PackError(
                f"{model_id} is a runtime binary; copy its pinned release archive to the other "
                "machine and use Import from folder, which verifies it before unpacking"
            )
        manifest = store.read_manifest(model_id)
        if not manifest:
            raise PackError(f"{model_id} is not installed through the hub (nothing verified to pack)")
        models.append((entry, manifest))

    if destination:
        target = Path(destination).expanduser()
        if target.is_dir():
            target = target / _default_name(model_ids)
    else:
        packs_dir().mkdir(parents=True, exist_ok=True)
        target = packs_dir() / _default_name(model_ids)
    target.parent.mkdir(parents=True, exist_ok=True)

    files_meta = []
    for entry, manifest in models:
        for item in manifest["files"]:
            path = store.safe_join(item["path"])
            sha = item.get("sha256") or store.file_digest(path)
            files_meta.append({"model": entry.id, "path": item["path"], "size": path.stat().st_size, "sha256": sha})

    header = {
        "format": PACK_FORMAT,
        "created_at": int(time.time()),
        "creator": "notevoice",
        "models": [{"id": entry.id, "name": entry.name, "revision": manifest.get("revision", "")}
                   for entry, manifest in models],
        "files": files_meta,
    }
    partial = target.with_suffix(target.suffix + ".part")
    with tarfile.open(partial, "w", format=tarfile.PAX_FORMAT) as bundle:
        data = json.dumps(header, indent=2).encode("utf-8")
        info = tarfile.TarInfo(MANIFEST)
        info.size = len(data)
        info.mtime = header["created_at"]
        import io

        bundle.addfile(info, io.BytesIO(data))
        for item in files_meta:
            bundle.add(store.safe_join(item["path"]), arcname=f"models/{item['path']}", recursive=False)
    partial.replace(target)
    return {
        "path": str(target),
        "bytes": target.stat().st_size,
        "models": [entry.id for entry, _ in models],
        "files": len(files_meta),
    }


def _default_name(model_ids: list[str]) -> str:
    stamp = time.strftime("%Y%m%d-%H%M%S")
    label = model_ids[0] if len(model_ids) == 1 else f"{len(model_ids)}-models"
    return f"notevoice-{label}-{stamp}.nvpack"


def _expected(model_id: str, relative: str) -> dict | None:
    entry = catalog.find(model_id)
    if entry is None:
        return None
    return catalog.pinned_hashes(entry).get(relative)


def import_pack(path: str) -> dict:
    source = Path(path).expanduser()
    if not source.is_file():
        raise PackError(f"pack not found: {source}")
    staging = store.hub_dir() / "staging" / f"import-{int(time.time() * 1000)}"
    staging.mkdir(parents=True, exist_ok=True)
    try:
        with tarfile.open(source, "r:*") as bundle:
            try:
                header_member = bundle.getmember(MANIFEST)
            except KeyError as error:
                raise PackError("not a NoteVoice model pack (manifest missing)") from error
            raw = bundle.extractfile(header_member)
            header = json.loads(raw.read().decode("utf-8")) if raw else {}
            if header.get("format") != PACK_FORMAT:
                raise PackError(f"unsupported pack format: {header.get('format')}")
            wanted = {f"models/{item['path']}": item for item in header.get("files", [])}
            for member in bundle.getmembers():
                if member.name == MANIFEST:
                    continue
                item = wanted.get(member.name)
                if item is None or not member.isfile():
                    raise PackError(f"unexpected entry in pack: {member.name}")
                store.safe_join(item["path"])  # refuse traversal before writing anything
                destination = (staging / item["path"]).resolve()
                if staging.resolve() not in destination.parents:
                    raise PackError(f"entry escapes staging: {member.name}")
                destination.parent.mkdir(parents=True, exist_ok=True)
                handle = bundle.extractfile(member)
                if handle is None:
                    raise PackError(f"unreadable entry: {member.name}")
                with handle, open(destination, "wb") as sink:
                    shutil.copyfileobj(handle, sink)

        # Verify everything before touching the live models folder.
        for item in header["files"]:
            staged = staging / item["path"]
            if not staged.is_file() or staged.stat().st_size != item["size"]:
                raise PackError(f"{item['path']}: missing or truncated in the pack")
            sha = store.file_digest(staged)
            if sha != item["sha256"]:
                raise PackError(f"{item['path']}: SHA-256 does not match the pack manifest")
            pinned = _expected(item["model"], item["path"])
            entry = catalog.find(item["model"])
            if entry is not None and entry.kind == "runtime":
                raise PackError("packs cannot carry runtime binaries; use Import from folder")
            if entry is not None:
                # Every model file must be one the catalogue pins, with the pinned bytes:
                # a pack cannot add or alter weights (pickled .pt files can run code).
                if pinned is None:
                    raise PackError(f"{item['path']}: not part of the pinned {item['model']} release")
                if pinned.get("sha256") and sha != pinned["sha256"]:
                    raise PackError(f"{item['path']}: does not match the catalogue's pinned SHA-256")
                if pinned.get("md5") and store.file_digest(staged, "md5") != pinned["md5"]:
                    raise PackError(f"{item['path']}: does not match the catalogue's pinned MD5")
                if pinned.get("git_sha1") and store.git_blob_sha1(staged) != pinned["git_sha1"]:
                    raise PackError(f"{item['path']}: does not match the catalogue's pinned content id")

        installed = []
        for model in header.get("models", []):
            entry = catalog.find(model["id"])
            if entry is None:
                continue
            records = []
            for item in header["files"]:
                if item["model"] != entry.id:
                    continue
                final = store.safe_join(item["path"])
                final.parent.mkdir(parents=True, exist_ok=True)
                os.replace(staging / item["path"], final)
                records.append({"path": item["path"], "size": item["size"], "sha256": item["sha256"]})
            store.write_manifest(entry, records, source=f"pack:{source.name}", revision=model.get("revision", ""))
            installed.append(entry.id)
        return {"imported": installed, "files": len(header["files"]), "pack": str(source)}
    finally:
        shutil.rmtree(staging, ignore_errors=True)


def scan_folder(path: str, apply: bool = False) -> dict:
    """Find catalogue files (by exact size, then hash) in a folder and copy them in."""
    folder = Path(path).expanduser()
    if not folder.is_dir():
        raise PackError(f"folder not found: {folder}")
    by_size: dict[int, list[tuple]] = {}
    for entry in catalog.entries():
        for spec in entry.files:
            if spec.size and (spec.sha256 or spec.md5):
                by_size.setdefault(spec.size, []).append((entry, spec))

    matches = []
    for root, _dirs, files in os.walk(folder):
        for name in files:
            candidate = Path(root) / name
            try:
                size = candidate.stat().st_size
            except OSError:
                continue
            for entry, spec in by_size.get(size, []):
                if spec.sha256:
                    ok = store.file_digest(candidate) == spec.sha256
                else:
                    ok = store.file_digest(candidate, "md5") == spec.md5
                if ok:
                    matches.append((entry, spec, candidate))
                    break

    copied: dict[str, list[dict]] = {}
    completed_runtime: list[str] = []
    report = []
    for entry, spec, candidate in matches:
        report.append({"model": entry.id, "file": spec.path, "found": str(candidate)})
        if not apply:
            continue
        final = store.safe_join(spec.path)
        final.parent.mkdir(parents=True, exist_ok=True)
        if final.resolve() != candidate.resolve():
            shutil.copy2(candidate, final)
        if spec.extract:
            from .downloader import _safe_extract

            written = _safe_extract(final, final.parent, spec.extract)
            final.unlink()
            records = []
            for extracted in written:
                if extracted.is_symlink() or not extracted.is_file():
                    continue
                relative = extracted.resolve().relative_to(store.models_dir().resolve()).as_posix()
                records.append({"path": relative, "size": extracted.stat().st_size, "sha256": ""})
            store.write_manifest(entry, records, source=f"folder:{folder}")
            completed_runtime.append(entry.id)
            continue
        copied.setdefault(entry.id, []).append(
            {"path": spec.path, "size": spec.size, "sha256": spec.sha256 or store.file_digest(final)}
        )

    completed = list(completed_runtime)
    if apply:
        for model_id, records in copied.items():
            entry = catalog.find(model_id)
            if entry and {spec.path for spec in entry.files} <= {item["path"] for item in records} | _present(entry):
                all_records = records + [
                    {"path": spec.path, "size": spec.size, "sha256": spec.sha256}
                    for spec in entry.files
                    if spec.path not in {item["path"] for item in records} and spec.path in _present(entry)
                ]
                store.write_manifest(entry, all_records, source=f"folder:{folder}")
                completed.append(model_id)
    return {"folder": str(folder), "matches": report, "installed": completed, "applied": apply}


def _present(entry) -> set[str]:
    present = set()
    for spec in entry.files:
        try:
            path = store.safe_join(spec.path)
        except ValueError:
            continue
        if path.is_file() and (not spec.size or path.stat().st_size == spec.size):
            present.add(spec.path)
    return present
