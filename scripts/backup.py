#!/usr/bin/env python3
"""Online backup and verification for a NoteVoice.ai data directory.

The gateway may stay running: SQLite's backup API produces a consistent copy
of `notevoice.db` (including the WAL) while writers continue, and audio files
are immutable once written. The archive contains the database snapshot, the
media folders and a manifest with the schema version, row counts and a SHA-256
of the snapshot, so a backup can be proven intact without restoring it.

    python3 scripts/backup.py                      # write ./notevoice-backup-*.tar.gz
    python3 scripts/backup.py --out /backups/nv.tar.gz
    python3 scripts/backup.py --verify /backups/nv.tar.gz

Standard library only, so it works on an air-gapped host with nothing installed
beyond Python 3.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sqlite3
import sys
import tarfile
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

FORMAT = 1
MEDIA_DIRS = ("audio", "recordings", "voices")
COUNTED = ("meetings", "segments", "voices", "generations", "captures")


def default_data_dir() -> Path:
    configured = os.environ.get("NOTEVOICE_DATA_DIR", "").strip()
    if configured:
        return Path(configured)
    return Path.home() / ".local" / "share" / "notevoice"


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def snapshot_database(source: Path, target: Path) -> None:
    """Consistent copy of a live SQLite database (WAL included)."""
    with sqlite3.connect(f"file:{quote(str(source))}?mode=ro", uri=True) as origin:
        with sqlite3.connect(target) as copy:
            origin.backup(copy)
            # Fold the WAL back into the main file so the snapshot is one file.
            copy.execute("PRAGMA wal_checkpoint(TRUNCATE)")
            copy.commit()


def read_manifest(source: Path) -> dict:
    with sqlite3.connect(source) as conn:
        schema_version = conn.execute("PRAGMA user_version").fetchone()[0]
        counts = {}
        for table in COUNTED:
            try:
                counts[table] = conn.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
            except sqlite3.Error:
                counts[table] = None
    return {"schema_version": schema_version, "counts": counts}


def create(data_dir: Path, out: Path) -> int:
    database = data_dir / "notevoice.db"
    if not database.is_file():
        print(f"error: no database at {database}", file=sys.stderr)
        print("hint: pass --data <dir> or set NOTEVOICE_DATA_DIR", file=sys.stderr)
        return 2

    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="notevoice-backup-") as workspace:
        snapshot = Path(workspace) / "notevoice.db"
        try:
            snapshot_database(database, snapshot)
        except sqlite3.Error as error:
            print(f"error: could not snapshot the database: {error}", file=sys.stderr)
            return 1

        info = read_manifest(snapshot)
        manifest = {
            "format": FORMAT,
            "product": "notevoice.ai",
            "created_at": datetime.now(timezone.utc).isoformat(),
            "source": str(data_dir.resolve()),
            "schema_version": info["schema_version"],
            "counts": info["counts"],
            "database": {
                "bytes": snapshot.stat().st_size,
                "sha256": sha256_file(snapshot),
            },
            "media": [name for name in MEDIA_DIRS if (data_dir / name).is_dir()],
        }
        manifest_path = Path(workspace) / "manifest.json"
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

        with tarfile.open(out, "w:gz") as archive:
            archive.add(snapshot, arcname="notevoice.db")
            archive.add(manifest_path, arcname="manifest.json")
            for name in MEDIA_DIRS:
                directory = data_dir / name
                if directory.is_dir():
                    archive.add(directory, arcname=name)

    size = out.stat().st_size
    print(f"wrote {out} ({size / 1024:.0f} KiB)")
    print(f"  schema v{manifest['schema_version']}  db sha256 {manifest['database']['sha256']}")
    print(
        "  counts: "
        + ", ".join(f"{key}={value}" for key, value in manifest["counts"].items())
    )
    print(f"  verify with: python3 scripts/backup.py --verify {out}")
    return 0


def verify(archive_path: Path) -> int:
    if not archive_path.is_file():
        print(f"error: no archive at {archive_path}", file=sys.stderr)
        return 2

    with tempfile.TemporaryDirectory(prefix="notevoice-verify-") as workspace:
        try:
            with tarfile.open(archive_path, "r:gz") as archive:
                members = [m for m in archive.getmembers() if m.name in {"notevoice.db", "manifest.json"}]
                if len(members) != 2:
                    print("error: archive is missing notevoice.db or manifest.json", file=sys.stderr)
                    return 1
                # Copy the two known members by hand: no path traversal, and no
                # dependency on the tar extraction filter API (Python 3.10+).
                for member in members:
                    handle = archive.extractfile(member)
                    if handle is None:
                        print(f"error: {member.name} is not a regular file", file=sys.stderr)
                        return 1
                    (Path(workspace) / member.name).write_bytes(handle.read())
        except (tarfile.TarError, OSError) as error:
            print(f"error: unreadable archive: {error}", file=sys.stderr)
            return 1

        root = Path(workspace)
        manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
        snapshot = root / "notevoice.db"
        actual = sha256_file(snapshot)
        if actual != manifest["database"]["sha256"]:
            print("error: database checksum does not match the manifest", file=sys.stderr)
            return 1

        try:
            with sqlite3.connect(snapshot) as conn:
                integrity = conn.execute("PRAGMA quick_check").fetchone()[0]
                version = conn.execute("PRAGMA user_version").fetchone()[0]
        except sqlite3.Error as error:
            print(f"error: snapshot is not a readable database: {error}", file=sys.stderr)
            return 1

        if integrity != "ok":
            print(f"error: sqlite integrity check failed: {integrity}", file=sys.stderr)
            return 1
        if version != manifest["schema_version"]:
            print("error: schema version disagrees with the manifest", file=sys.stderr)
            return 1

    print(f"ok {archive_path}")
    print(f"  created {manifest['created_at']}  schema v{version}")
    print(f"  db sha256 {actual}")
    print(
        "  counts: "
        + ", ".join(f"{key}={value}" for key, value in manifest["counts"].items())
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Back up or verify a NoteVoice data directory.")
    parser.add_argument("--data", type=Path, default=default_data_dir(), help="data directory")
    parser.add_argument("--out", type=Path, help="archive path (default: ./notevoice-backup-<UTC>.tar.gz)")
    parser.add_argument("--verify", type=Path, metavar="ARCHIVE", help="verify an existing backup")
    args = parser.parse_args(argv)

    if args.verify:
        return verify(args.verify)

    stamp = datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S")
    out = args.out or Path.cwd() / f"notevoice-backup-{stamp}.tar.gz"
    return create(args.data, out)


if __name__ == "__main__":
    raise SystemExit(main())
