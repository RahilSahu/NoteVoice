#!/usr/bin/env python3
"""Regenerate engine/notevoice_engine/hub/snapshots.lock.json.

For every Hugging Face snapshot in the model catalogue this records each file
(path, size, SHA-256 for LFS files or git blob id for small files) at the
pinned revision. The downloader and the model-pack importer verify against
this lockfile, so neither a mirror nor a pack can substitute different bytes.

Run from the repository root (needs network):  python3 scripts/hub-lock.py
"""
import json
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "engine"))

from notevoice_engine.hub import catalog  # noqa: E402
from notevoice_engine.hub.downloader import _matches  # noqa: E402

ENDPOINT = "https://huggingface.co"


def tree(repo: str, revision: str) -> list[dict]:
    url = f"{ENDPOINT}/api/models/{repo}/tree/{revision}?recursive=true"
    with urllib.request.urlopen(url, timeout=60) as response:
        return [item for item in json.load(response) if item.get("type") == "file"]


def main() -> int:
    lock = {}
    for entry in catalog.entries():
        if entry.hf is None:
            continue
        snap = entry.hf
        files = []
        for item in tree(snap.repo, snap.revision):
            if not _matches(item["path"], snap.include, snap.exclude):
                continue
            lfs = item.get("lfs") or {}
            files.append({
                "path": item["path"],
                "size": int(item.get("size") or lfs.get("size") or 0),
                "sha256": lfs.get("oid", ""),
                "git_sha1": "" if lfs else item.get("oid", ""),
            })
        lock[entry.id] = {"repo": snap.repo, "revision": snap.revision, "files": files}
        total = sum(f["size"] for f in files)
        print(f"{entry.id:28} {len(files):3} files {total / 1e9:6.2f} GB")
    out = ROOT / "engine/notevoice_engine/hub/snapshots.lock.json"
    out.write_text(json.dumps(lock, indent=1, sort_keys=True) + "\n")
    print(f"wrote {out.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
