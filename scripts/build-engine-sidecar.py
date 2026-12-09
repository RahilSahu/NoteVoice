#!/usr/bin/env python3
"""Freeze the Python engine into one executable for the desktop app.

Produces desktop/src-tauri/binaries/notevoice-engine-<target-triple>[.exe],
the sidecar Tauri bundles next to the app. Runs on the platform it targets
(CI builds one per OS). Needs:  pip install pyinstaller "./engine[local]"

    python3 scripts/build-engine-sidecar.py [--target <rust-triple>]
"""

from __future__ import annotations

import argparse
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ENGINE = ROOT / "engine"
OUT = ROOT / "desktop" / "src-tauri" / "binaries"

# Runtimes whose data files (espeak-ng voices, ONNX providers, CTranslate2
# libraries, whisper.cpp shared objects) must travel with the executable.
COLLECT_ALL = [
    "notevoice_engine", "kokoro_onnx", "piper_tts", "espeakng_loader", "phonemizer",
    "onnxruntime", "onnx_asr", "faster_whisper", "ctranslate2", "pywhispercpp",
    "tokenizers", "soundfile",
]


def host_triple() -> str:
    try:
        out = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
        return next(line.split(": ")[1] for line in out.splitlines() if line.startswith("host: "))
    except (OSError, subprocess.CalledProcessError, StopIteration):
        machine = platform.machine().lower()
        arch = "aarch64" if machine in {"arm64", "aarch64"} else "x86_64"
        return {
            "Darwin": f"{arch}-apple-darwin",
            "Windows": f"{arch}-pc-windows-msvc",
        }.get(platform.system(), f"{arch}-unknown-linux-gnu")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--target", default=host_triple())
    args = parser.parse_args()
    try:
        import PyInstaller.__main__ as pyinstaller  # noqa: N813
    except ImportError:
        print("pip install pyinstaller first", file=sys.stderr)
        return 1

    build = ROOT / "build" / "sidecar"
    shutil.rmtree(build, ignore_errors=True)
    build.mkdir(parents=True)
    entry = build / "notevoice_engine_entry.py"
    entry.write_text("from notevoice_engine.__main__ import main\n\nmain()\n", encoding="utf-8")

    present = []
    for module in COLLECT_ALL:
        try:
            __import__(module)
            present.append(module)
        except ImportError:
            print(f"  skip {module} (not installed)")
    argv = [
        str(entry), "--onefile", "--noconfirm", "--clean",
        "--name", "notevoice-engine",
        "--distpath", str(build / "dist"),
        "--workpath", str(build / "work"),
        "--specpath", str(build),
        "--paths", str(ENGINE),
    ]
    for module in present:
        argv += ["--collect-all", module]
    pyinstaller.run(argv)

    suffix = ".exe" if os.name == "nt" else ""
    built = build / "dist" / f"notevoice-engine{suffix}"
    OUT.mkdir(parents=True, exist_ok=True)
    target = OUT / f"notevoice-engine-{args.target}{suffix}"
    shutil.copy2(built, target)
    print(f"wrote {target.relative_to(ROOT)} ({target.stat().st_size / 1e6:.1f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
