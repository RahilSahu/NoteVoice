"""Download models ahead of time: image builds, air-gapped servers, CI.

    python -m notevoice_engine.hub.preload light
    python -m notevoice_engine.hub.preload whisper-cpp-base-en kokoro-82m-int8
    python -m notevoice_engine.hub.preload --dest /opt/notevoice/seed-models balanced

A tier name (light, balanced, best) expands to that tier's models plus the
llama.cpp runtime for this platform. Every file is checked against the
catalogue's pinned checksums, exactly as an install from the console is.
"""

from __future__ import annotations

import argparse
import os
import sys


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="notevoice-preload", description=__doc__.split("\n\n")[0])
    parser.add_argument("models", nargs="+", help="tier name or model ids from the catalogue")
    parser.add_argument("--dest", help="models directory (default: NOTEVOICE_MODELS_DIR)")
    args = parser.parse_args(argv)
    os.environ.setdefault("NOTEVOICE_ALLOW_MODEL_DOWNLOAD", "1")

    from pathlib import Path

    from ..config import settings
    from . import catalog, system
    from .downloader import manager

    if args.dest:
        settings.models_dir = Path(args.dest).resolve()
    settings.models_dir.mkdir(parents=True, exist_ok=True)
    print(f"models directory: {settings.models_dir}", flush=True)

    wanted: list[str] = []
    for name in args.models:
        for part in (p.strip() for p in name.split(",")):
            if not part:
                continue
            if part in system.TIERS:
                wanted.extend(system._with_runtime(system.TIERS[part]["models"]))
            elif catalog.find(part):
                wanted.append(part)
            else:
                print(f"unknown model or tier: {part}", file=sys.stderr)
                return 2
    wanted = list(dict.fromkeys(wanted))

    failed = 0
    for model_id in wanted:
        entry = catalog.find(model_id)
        print(f"→ {model_id} ({catalog.exact_size(entry) / 1e6:.0f} MB, {entry.license})", flush=True)
        job = manager.wait(manager.submit(model_id).id, timeout=6 * 3600)
        if job.state != "done":
            failed += 1
            print(f"  ✗ {job.state}: {job.error}", file=sys.stderr, flush=True)
        else:
            print("  ✓ verified", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
