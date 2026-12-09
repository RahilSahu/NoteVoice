"""Machine check for the setup wizard: RAM, CPU, GPU, disk and starter tiers."""

from __future__ import annotations

import os
import platform
import shutil
import subprocess
import urllib.error
import urllib.request

from . import catalog, policy, store


def _ram_mb() -> int:
    try:
        if hasattr(os, "sysconf") and "SC_PHYS_PAGES" in os.sysconf_names:
            return int(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / (1024 * 1024))
    except (ValueError, OSError):
        pass
    if platform.system() == "Windows":
        try:
            import ctypes

            class MemoryStatus(ctypes.Structure):
                _fields_ = [
                    ("dwLength", ctypes.c_ulong), ("dwMemoryLoad", ctypes.c_ulong),
                    ("ullTotalPhys", ctypes.c_ulonglong), ("ullAvailPhys", ctypes.c_ulonglong),
                    ("ullTotalPageFile", ctypes.c_ulonglong), ("ullAvailPageFile", ctypes.c_ulonglong),
                    ("ullTotalVirtual", ctypes.c_ulonglong), ("ullAvailVirtual", ctypes.c_ulonglong),
                    ("sullAvailExtendedVirtual", ctypes.c_ulonglong),
                ]

            status = MemoryStatus()
            status.dwLength = ctypes.sizeof(MemoryStatus)
            ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status))  # type: ignore[attr-defined]
            return int(status.ullTotalPhys / (1024 * 1024))
        except Exception:  # pragma: no cover - platform specific
            return 0
    return 0


def _gpu() -> dict:
    system = platform.system()
    if system == "Darwin" and platform.machine().lower() in {"arm64", "aarch64"}:
        return {"kind": "metal", "name": "Apple Silicon GPU", "vram_mb": 0}
    smi = shutil.which("nvidia-smi")
    if smi:
        try:
            out = subprocess.run(
                [smi, "--query-gpu=name,memory.total", "--format=csv,noheader,nounits"],
                capture_output=True, text=True, timeout=5,
            )
            line = (out.stdout or "").strip().splitlines()[0]
            name, memory = [part.strip() for part in line.split(",", 1)]
            return {"kind": "cuda", "name": name, "vram_mb": int(float(memory))}
        except (OSError, IndexError, ValueError, subprocess.SubprocessError):
            pass
    if os.path.exists("/dev/kfd"):
        return {"kind": "rocm", "name": "AMD GPU (ROCm)", "vram_mb": 0}
    if shutil.which("vulkaninfo"):
        return {"kind": "vulkan", "name": "Vulkan-capable GPU", "vram_mb": 0}
    return {"kind": "cpu", "name": "", "vram_mb": 0}


def _module(name: str) -> bool:
    import importlib.util

    try:
        return importlib.util.find_spec(name) is not None
    except (ImportError, ValueError):
        return False


def runtimes() -> dict:
    from .runtime import server_binary

    return {
        "kokoro_onnx": _module("kokoro_onnx"),
        "piper": _module("piper_tts") or _module("piper"),
        "faster_whisper": _module("faster_whisper"),
        "pywhispercpp": _module("pywhispercpp"),
        "onnx_asr": _module("onnx_asr"),
        "torch": _module("torch"),
        "qwen_tts": _module("qwen_tts"),
        "chatterbox": _module("chatterbox"),
        "llama_server": bool(server_binary()),
        "llama_cpp_python": _module("llama_cpp"),
        "ffmpeg": bool(shutil.which(os.environ.get("NOTEVOICE_FFMPEG", "ffmpeg") or "ffmpeg")),
    }


def host_reachable(timeout: float = 4.0) -> bool | None:
    """Only called when the wizard asks and offline mode is off."""
    if policy.is_offline():
        return None
    try:
        request = urllib.request.Request(f"{policy.hf_endpoint()}/api/models?limit=1", method="GET")
        with urllib.request.urlopen(request, timeout=timeout):  # noqa: S310 - fixed host
            return True
    except (urllib.error.URLError, OSError, TimeoutError):
        return False


TIERS = {
    # Every starter is commercially licensed and runs on CPU.
    "light": {
        "label": "Light",
        "summary": "Fast on any laptop (8 GB RAM is plenty)",
        "models": ["whisper-cpp-base-en", "kokoro-82m-int8", "qwen2.5-1.5b-instruct"],
    },
    "balanced": {
        "label": "Balanced",
        "summary": "Better multilingual accuracy and summaries (12 GB+ RAM)",
        "models": ["whisper-cpp-small-q5_1", "kokoro-82m", "qwen3-1.7b"],
    },
    "best": {
        "label": "Best",
        "summary": "Near-human transcripts and the strongest local minutes (16 GB+ RAM or a GPU)",
        "models": ["whisper-cpp-large-v3-turbo-q5_0", "kokoro-82m", "qwen3-4b"],
    },
}


def _with_runtime(models: list[str]) -> list[str]:
    plat = catalog.host_platform()
    runtime = f"llama-cpp-{plat}"
    if catalog.find(runtime) and any((catalog.find(m) or None) and catalog.find(m).kind == "llm" for m in models):
        return models + [runtime]
    return models


def check(probe_network: bool = False) -> dict:
    ram = _ram_mb()
    gpu = _gpu()
    disk = store.disk()
    free_gb = disk["disk_free_bytes"] / 1e9
    tiers = {}
    for key, tier in TIERS.items():
        ids = _with_runtime(tier["models"])
        size = sum(catalog.exact_size(catalog.find(i)) for i in ids if catalog.find(i))
        need_ram = max((catalog.find(i).ram_mb for i in ids if catalog.find(i)), default=0)
        installed = [i for i in ids if catalog.find(i) and store.is_installed(catalog.find(i))]
        reasons = []
        if size * 1.1 > disk["disk_free_bytes"]:
            reasons.append(f"needs {size / 1e9:.1f} GB, {free_gb:.1f} GB free")
        if policy.is_offline() and len(installed) < len(ids):
            reasons.append("offline mode is on")
        tiers[key] = {
            **tier,
            "models": ids,
            "download_bytes": sum(
                catalog.exact_size(catalog.find(i)) for i in ids
                if catalog.find(i) and i not in installed
            ),
            "ram_mb": need_ram,
            "installed": installed,
            "disabled_reason": "; ".join(reasons),
        }
    if gpu["kind"] in {"cuda", "metal"} or ram >= 16000:
        recommended = "best"
    elif ram >= 12000:
        recommended = "balanced"
    else:
        recommended = "light"
    return {
        "platform": catalog.host_platform(),
        "os": f"{platform.system()} {platform.release()}",
        "python": platform.python_version(),
        "cpu_cores": os.cpu_count() or 1,
        "ram_mb": ram,
        "gpu": gpu,
        "disk": disk,
        "runtimes": runtimes(),
        "network": policy.status(),
        "model_host_reachable": host_reachable() if probe_network else None,
        "tiers": tiers,
        "recommended_tier": recommended,
    }
