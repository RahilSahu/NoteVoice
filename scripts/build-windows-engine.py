#!/usr/bin/env python3
"""Build the Windows engine for the desktop installer — from any OS.

Produces, under desktop/src-tauri/:
  engine-windows/   CPython 3.12 (official embeddable build) + the engine and
                    its Windows wheels (whisper.cpp, faster-whisper, Parakeet,
                    Kokoro, Piper) in Lib/site-packages
  ffmpeg-windows/   ffmpeg.exe (MP3/M4B/Opus exports and dubbing) + licence

Tauri bundles both as resources (tauri.windows.conf.json); the app starts the
engine with engine\\python.exe -m notevoice_engine. Nothing is compiled: every
dependency is an official win_amd64 wheel, so this runs on Linux CI too.

    python3 scripts/build-windows-engine.py [--extras local] [--no-ffmpeg]

Every download is pinned: python.org's embeddable zip is checked against the
MD5 python.org publishes and a SHA-256; pip resolves wheels for win_amd64.
"""

from __future__ import annotations

import argparse
import hashlib
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TAURI = ROOT / "desktop" / "src-tauri"
ENGINE_OUT = TAURI / "engine-windows"
FFMPEG_OUT = TAURI / "ffmpeg-windows"

PYTHON_VERSION = "3.12.8"
PYTHON_URL = f"https://www.python.org/ftp/python/{PYTHON_VERSION}/python-{PYTHON_VERSION}-embed-amd64.zip"
PYTHON_MD5 = "1e86b04bc7d27c5c06edf8f617e1184a"  # as published on python.org
PYTHON_SHA256 = "8d3f33be9eb810f23c102f08475af2854e50484b8e4e06275e937be61ce3d2fb"

# Gyan.dev "essentials" build (GPLv3 ffmpeg.exe, run as a separate program).
FFMPEG_URL = "https://github.com/GyanD/codexffmpeg/releases/download/7.1/ffmpeg-7.1-essentials_build.zip"
FFMPEG_SHA256 = "fa7d4d7e795db0e2503f49f105f46ed5852386f0cfdd819899be3b65ebde24fc"

# Large files the engine never uses at runtime.
PRUNE = ["__pycache__", "tests", "test", "*.pyi", "*.pdb"]


def download(url: str, dest: Path, sha256: str, md5: str | None = None) -> Path:
    if not dest.exists():
        print(f"  downloading {url}", flush=True)
        with urllib.request.urlopen(url, timeout=120) as response, open(dest.with_suffix(".part"), "wb") as out:
            shutil.copyfileobj(response, out, length=1 << 20)
        dest.with_suffix(".part").rename(dest)
    data = dest.read_bytes()
    if hashlib.sha256(data).hexdigest() != sha256 or (md5 and hashlib.md5(data).hexdigest() != md5):
        dest.unlink()
        raise SystemExit(f"checksum mismatch for {url} — refusing to bundle it")
    return dest


def build_engine(cache: Path, extras: str) -> None:
    print("Windows engine: embeddable CPython", PYTHON_VERSION, flush=True)
    shutil.rmtree(ENGINE_OUT, ignore_errors=True)
    ENGINE_OUT.mkdir(parents=True)
    with zipfile.ZipFile(download(PYTHON_URL, cache / Path(PYTHON_URL).name, PYTHON_SHA256, PYTHON_MD5)) as archive:
        archive.extractall(ENGINE_OUT)
    tag = "".join(PYTHON_VERSION.split(".")[:2])
    # The ._pth file is the embeddable build's sys.path: add site-packages and
    # enable `site` so .pth files (pywin32-style packages) work.
    (ENGINE_OUT / f"python{tag}._pth").write_text(
        f"python{tag}.zip\n.\nLib\\site-packages\nimport site\n", encoding="ascii"
    )

    print("Windows engine: wheels", flush=True)
    wheels = cache / "wheels"
    shutil.rmtree(wheels, ignore_errors=True)
    subprocess.run(
        [sys.executable, "-m", "pip", "wheel", str(ROOT / "engine"), "--no-deps", "-w", str(wheels), "-q"],
        check=True,
    )
    engine_wheel = next(wheels.glob("notevoice_engine-*.whl"))
    requirement = f"{engine_wheel}[{extras}]" if extras else str(engine_wheel)
    subprocess.run(
        [
            sys.executable, "-m", "pip", "install", "--quiet", "--no-compile",
            "--target", str(ENGINE_OUT / "Lib" / "site-packages"),
            "--platform", "win_amd64", "--python-version", PYTHON_VERSION.rsplit(".", 1)[0],
            "--implementation", "cp", "--abi", f"cp{tag}", "--only-binary=:all:",
            requirement,
        ],
        check=True,
    )
    site = ENGINE_OUT / "Lib" / "site-packages"
    for pattern in PRUNE:
        for path in list(site.rglob(pattern)):
            if path.is_dir():
                shutil.rmtree(path, ignore_errors=True)
            elif path.exists():
                path.unlink()
    # Console scripts pip wrote are Linux shebang stubs here; the app never uses them.
    shutil.rmtree(site / "bin", ignore_errors=True)
    size = sum(p.stat().st_size for p in ENGINE_OUT.rglob("*") if p.is_file())
    print(f"  wrote {ENGINE_OUT.relative_to(ROOT)} ({size / 1e6:.0f} MB)", flush=True)


def build_ffmpeg(cache: Path) -> None:
    print("Windows ffmpeg", flush=True)
    shutil.rmtree(FFMPEG_OUT, ignore_errors=True)
    FFMPEG_OUT.mkdir(parents=True)
    with zipfile.ZipFile(download(FFMPEG_URL, cache / Path(FFMPEG_URL).name, FFMPEG_SHA256)) as archive:
        for member in archive.namelist():
            name = Path(member).name
            if member.endswith("/bin/ffmpeg.exe") or name in {"LICENSE", "README.txt"}:
                target = FFMPEG_OUT / ("FFMPEG-" + name if name != "ffmpeg.exe" else name)
                target.write_bytes(archive.read(member))
    (FFMPEG_OUT / "SOURCE.txt").write_text(
        "ffmpeg.exe is the unmodified Gyan.dev 'essentials' build of FFmpeg 7.1, licensed GPLv3\n"
        "(see FFMPEG-LICENSE). NoteVoice runs it as a separate program. Corresponding source:\n"
        "https://ffmpeg.org/releases/ffmpeg-7.1.tar.xz — build details: https://www.gyan.dev/ffmpeg/builds/\n",
        encoding="utf-8",
    )
    print(f"  wrote {FFMPEG_OUT.relative_to(ROOT)}", flush=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--extras", default="local", help="engine extras to bundle (default: local)")
    parser.add_argument("--no-ffmpeg", action="store_true", help="skip bundling ffmpeg.exe")
    parser.add_argument("--cache", type=Path, default=Path(tempfile.gettempdir()) / "notevoice-windows-build")
    args = parser.parse_args()
    args.cache.mkdir(parents=True, exist_ok=True)
    build_engine(args.cache, args.extras)
    if args.no_ffmpeg:
        shutil.rmtree(FFMPEG_OUT, ignore_errors=True)
        FFMPEG_OUT.mkdir(parents=True)
        (FFMPEG_OUT / "README.txt").write_text("ffmpeg not bundled; install it and put it on PATH.\n")
    else:
        build_ffmpeg(args.cache)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
