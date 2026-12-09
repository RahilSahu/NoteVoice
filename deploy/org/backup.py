"""Consistent NoteVoice backups for the organisation server.

    python backup.py            one backup now
    python backup.py --loop     one backup per day at NOTEVOICE_BACKUP_AT (UTC)
    python backup.py --restore backups/notevoice-20261209T023000Z.tar.gz

A backup is one .tar.gz holding a consistent SQLite snapshot (online backup
API, safe while the gateway is writing) plus the voice samples, meeting
recordings and stories that the database points at. Models are not backed up:
they re-install from the catalogue (or a model pack) with verified checksums.
Backups older than NOTEVOICE_BACKUP_DAYS are deleted.
"""

from __future__ import annotations

import argparse
import datetime as dt
import os
import sqlite3
import sys
import tarfile
import tempfile
import time
from pathlib import Path

DATA = Path(os.environ.get("NOTEVOICE_DATA_DIR", "/data"))
TARGET = Path(os.environ.get("NOTEVOICE_BACKUP_DIR", "/backups"))
KEEP_DAYS = int(os.environ.get("NOTEVOICE_BACKUP_DAYS", "14"))
AT = os.environ.get("NOTEVOICE_BACKUP_AT", "02:30")
# User content worth keeping; models and caches are re-downloadable.
FOLDERS = ["voices", "recordings", "audio", "stories", "dubs"]


def log(message: str) -> None:
    print(f"{dt.datetime.now(dt.timezone.utc).isoformat(timespec='seconds')} backup: {message}", flush=True)


def backup_once() -> Path:
    TARGET.mkdir(parents=True, exist_ok=True)
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    final = TARGET / f"notevoice-{stamp}.tar.gz"
    database = DATA / "notevoice.db"
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR", "/tmp")) as scratch:
        snapshot = Path(scratch) / "notevoice.db"
        if database.exists():
            source = sqlite3.connect(f"file:{database}?mode=ro", uri=True, timeout=60)
            dest = sqlite3.connect(snapshot)
            with dest:
                source.backup(dest)
            check = dest.execute("PRAGMA integrity_check").fetchone()[0]
            source.close()
            dest.close()
            if check != "ok":
                raise RuntimeError(f"snapshot failed integrity check: {check}")
        partial = final.with_suffix(".partial")
        with tarfile.open(partial, "w:gz") as archive:
            if snapshot.exists():
                archive.add(snapshot, arcname="notevoice.db")
            for folder in FOLDERS:
                path = DATA / folder
                if path.is_dir():
                    archive.add(path, arcname=folder)
        os.chmod(partial, 0o600)
        partial.rename(final)
    log(f"wrote {final.name} ({final.stat().st_size / 1e6:.1f} MB)")
    prune()
    return final


def prune() -> None:
    cutoff = time.time() - KEEP_DAYS * 86400
    for old in TARGET.glob("notevoice-*.tar.gz"):
        if old.stat().st_mtime < cutoff:
            old.unlink()
            log(f"pruned {old.name}")


def restore(archive_path: Path) -> None:
    """Unpack a backup into the data directory (stop the gateway first)."""
    with tarfile.open(archive_path, "r:gz") as archive:
        for member in archive.getmembers():
            name = Path(member.name)
            if name.is_absolute() or ".." in name.parts or not (member.isfile() or member.isdir()):
                raise RuntimeError(f"refusing unsafe archive entry: {member.name}")
        # A stale write-ahead log from the old database must not be replayed
        # onto the restored one.
        for leftover in ("notevoice.db-wal", "notevoice.db-shm"):
            (DATA / leftover).unlink(missing_ok=True)
        archive.extractall(DATA, filter="data")
    log(f"restored {archive_path} into {DATA}")


def seconds_until(at: str) -> float:
    hour, minute = (int(part) for part in at.split(":", 1))
    now = dt.datetime.now(dt.timezone.utc)
    nxt = now.replace(hour=hour, minute=minute, second=0, microsecond=0)
    if nxt <= now:
        nxt += dt.timedelta(days=1)
    return (nxt - now).total_seconds()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--loop", action="store_true", help="back up daily at NOTEVOICE_BACKUP_AT (UTC)")
    parser.add_argument("--restore", type=Path, help="restore this archive into the data directory")
    args = parser.parse_args()
    if args.restore:
        restore(args.restore)
        return 0
    if not args.loop:
        backup_once()
        return 0
    log(f"daily backups at {AT} UTC into {TARGET}, kept {KEEP_DAYS} days")
    while True:
        time.sleep(seconds_until(AT))
        try:
            backup_once()
        except Exception as error:  # keep the loop alive; the log shows it
            log(f"FAILED: {error}")


if __name__ == "__main__":
    sys.exit(main())
