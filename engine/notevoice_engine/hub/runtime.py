"""Managed local LLM runtime.

Runs an installed GGUF model with the pinned llama.cpp server on a random
loopback port, on demand, and stops it after it has been idle. If the
``llama_cpp`` Python bindings are installed they are used in-process instead,
so a pip-only setup works without the binary.

The server is never bound to anything but 127.0.0.1 and is started with no
web UI, so it adds no reachable surface beyond this engine process.
"""

from __future__ import annotations

import json
import logging
import os
import re
import shutil
import socket
import subprocess
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

from ..config import settings
from . import catalog, store

logger = logging.getLogger("notevoice.llm")

_THINK = re.compile(r"<think>.*?</think>\s*", re.DOTALL)


def strip_reasoning(text: str) -> str:
    return _THINK.sub("", text or "").strip()


def _module(name: str) -> bool:
    import importlib.util

    try:
        return importlib.util.find_spec(name) is not None
    except (ImportError, ValueError):
        return False


def server_binary() -> Path | None:
    explicit = os.environ.get("NOTEVOICE_LLAMA_SERVER", "").strip()
    if explicit:
        path = Path(explicit)
        if path.is_file():
            return path
        found = shutil.which(explicit)
        return Path(found) if found else None
    exe = "llama-server.exe" if os.name == "nt" else "llama-server"
    root = store.models_dir() / "runtime" / "llama.cpp"
    if root.exists():
        plat = catalog.host_platform()
        preferred = sorted(root.glob(f"{plat}*/**/{exe}"))
        others = sorted(root.glob(f"**/{exe}"))
        for candidate in preferred + others:
            if candidate.is_file():
                return candidate
    found = shutil.which("llama-server")
    return Path(found) if found else None


def installed_models() -> list[dict]:
    result = []
    for entry in store.installed_entries(kind="llm"):
        path = store.installed_path(entry, ".gguf")
        if path:
            result.append({"id": entry.id, "name": entry.name, "path": str(path), "tier": entry.tier})
    # GGUF files dropped into models/llm by hand are usable too.
    folder = store.models_dir() / "llm"
    known = {item["path"] for item in result}
    if folder.exists():
        for path in sorted(folder.glob("*.gguf")):
            if str(path) not in known:
                result.append({"id": path.stem, "name": path.name, "path": str(path), "tier": ""})
    return result


def resolve_model(name: str = "") -> dict | None:
    models = installed_models()
    if not models:
        return None
    wanted = (name or os.environ.get("NOTEVOICE_LLM_MODEL", "")).strip()
    if wanted:
        for item in models:
            if wanted in {item["id"], item["name"], Path(item["path"]).name}:
                return item
    ranking = {"best": 0, "balanced": 1, "light": 2, "": 3}
    # Prefer the most capable installed model that fits comfortably in RAM.
    total_mb = _total_ram_mb()
    fitting = []
    for item in models:
        entry = catalog.find(item["id"])
        need = entry.ram_mb if entry else 0
        if not total_mb or not need or need < total_mb * 0.6:
            fitting.append(item)
    pool = fitting or models
    return sorted(pool, key=lambda item: ranking.get(item["tier"], 3))[0]


def _total_ram_mb() -> int:
    try:
        if hasattr(os, "sysconf") and "SC_PHYS_PAGES" in os.sysconf_names:
            return int(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / (1024 * 1024))
    except (ValueError, OSError):
        pass
    return 0


def availability() -> tuple[bool, str]:
    if not installed_models():
        return False, "no local LLM installed — download one in Settings → Models (e.g. Qwen2.5 1.5B)"
    if _module("llama_cpp") or server_binary():
        return True, ""
    return False, (
        "a GGUF model is installed but no runtime: install the llama.cpp server for this platform "
        "in Settings → Models, or pip install llama-cpp-python"
    )


class _Server:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._process: subprocess.Popen | None = None
        self._port = 0
        self._model_path = ""
        self._last_used = 0.0
        self._reaper: threading.Thread | None = None

    def base_url(self, model_path: str) -> str:
        with self._lock:
            if self._process and self._process.poll() is None and self._model_path == model_path:
                self._last_used = time.time()
                return f"http://127.0.0.1:{self._port}"
            self._stop_locked()
            binary = server_binary()
            if binary is None:
                raise RuntimeError("llama.cpp server is not installed")
            self._port = _free_port()
            threads = max(1, (os.cpu_count() or 4) - 1)
            ctx = int(os.environ.get("NOTEVOICE_LLM_CTX", "8192") or 8192)
            args = [
                str(binary), "-m", model_path, "--host", "127.0.0.1", "--port", str(self._port),
                "-c", str(ctx), "-t", str(threads), "--jinja", "--no-webui",
            ]
            gpu_layers = os.environ.get("NOTEVOICE_LLM_GPU_LAYERS", "").strip()
            if gpu_layers:
                args += ["-ngl", gpu_layers]
            log_path = settings.data_dir / "logs" / "llama-server.log"
            log_path.parent.mkdir(parents=True, exist_ok=True)
            env = dict(os.environ)
            lib_dir = str(binary.parent)
            env["LD_LIBRARY_PATH"] = lib_dir + os.pathsep + env.get("LD_LIBRARY_PATH", "")
            env["DYLD_LIBRARY_PATH"] = lib_dir + os.pathsep + env.get("DYLD_LIBRARY_PATH", "")
            log = open(log_path, "ab")  # noqa: SIM115 - handed to the child
            creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
            self._process = subprocess.Popen(  # noqa: S603 - fixed argv, loopback only
                args, stdout=log, stderr=subprocess.STDOUT, env=env, cwd=lib_dir,
                creationflags=creationflags,
            )
            self._model_path = model_path
            url = f"http://127.0.0.1:{self._port}"
            deadline = time.time() + float(os.environ.get("NOTEVOICE_LLM_START_TIMEOUT", "180"))
            while time.time() < deadline:
                if self._process.poll() is not None:
                    raise RuntimeError(f"llama.cpp server exited at start-up; see {log_path}")
                try:
                    with urllib.request.urlopen(f"{url}/health", timeout=2) as response:
                        if response.status == 200:
                            break
                except (urllib.error.URLError, OSError):
                    pass
                time.sleep(0.5)
            else:
                self._stop_locked()
                raise RuntimeError("llama.cpp server did not become ready in time")
            self._last_used = time.time()
            self._start_reaper()
            logger.info("llama.cpp server started on %s with %s", url, Path(model_path).name)
            return url

    def _start_reaper(self) -> None:
        if self._reaper and self._reaper.is_alive():
            return

        def reap() -> None:
            idle = float(os.environ.get("NOTEVOICE_LLM_IDLE_SECS", "600") or 600)
            while True:
                time.sleep(15)
                with self._lock:
                    if self._process is None:
                        return
                    if time.time() - self._last_used > idle:
                        logger.info("stopping idle llama.cpp server")
                        self._stop_locked()
                        return

        self._reaper = threading.Thread(target=reap, name="llm-reaper", daemon=True)
        self._reaper.start()

    def touch(self) -> None:
        self._last_used = time.time()

    def stop(self) -> bool:
        with self._lock:
            return self._stop_locked()

    def _stop_locked(self) -> bool:
        process = self._process
        self._process = None
        self._model_path = ""
        if process is None or process.poll() is not None:
            return False
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
        return True

    def status(self) -> dict:
        running = bool(self._process and self._process.poll() is None)
        return {
            "running": running,
            "port": self._port if running else None,
            "model": Path(self._model_path).name if running else "",
            "idle_seconds": int(time.time() - self._last_used) if running else None,
        }


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


server = _Server()
_inprocess: dict[str, object] = {}
_inprocess_lock = threading.Lock()


def chat(messages: list[dict], model: str = "", temperature: float = 0.2, max_tokens: int = 1536) -> tuple[str, str]:
    """One chat completion on the local model. Returns (text, model_name)."""
    chosen = resolve_model(model)
    if chosen is None:
        raise RuntimeError(availability()[1])
    path = chosen["path"]

    if server_binary() is not None:
        url = server.base_url(path)
        payload = {
            "messages": messages,
            "temperature": temperature,
            "max_tokens": max_tokens,
            "stream": False,
            # Qwen3 thinks by default; minutes need the answer, not the scratchpad.
            "chat_template_kwargs": {"enable_thinking": False},
        }
        request = urllib.request.Request(
            f"{url}/v1/chat/completions",
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        timeout = float(os.environ.get("NOTEVOICE_LLM_TIMEOUT", "600") or 600)
        with urllib.request.urlopen(request, timeout=timeout) as response:  # noqa: S310 - loopback
            data = json.loads(response.read().decode("utf-8"))
        server.touch()
        choices = data.get("choices") or []
        text = choices[0]["message"]["content"] if choices else ""
        return strip_reasoning(str(text)), chosen["id"]

    if _module("llama_cpp"):
        from llama_cpp import Llama  # type: ignore

        with _inprocess_lock:
            engine = _inprocess.get(path)
            if engine is None:
                _inprocess.clear()
                engine = Llama(
                    model_path=path,
                    n_ctx=int(os.environ.get("NOTEVOICE_LLM_CTX", "8192") or 8192),
                    verbose=False,
                )
                _inprocess[path] = engine
            result = engine.create_chat_completion(  # type: ignore[attr-defined]
                messages=messages, temperature=temperature, max_tokens=max_tokens
            )
        text = result["choices"][0]["message"]["content"]
        return strip_reasoning(str(text)), chosen["id"]

    raise RuntimeError(availability()[1])


def unload() -> list[str]:
    freed = []
    if server.stop():
        freed.append("llama-server")
    with _inprocess_lock:
        if _inprocess:
            _inprocess.clear()
            freed.append("llama-cpp-python")
    return freed


def status() -> dict:
    available, reason = availability()
    binary = server_binary()
    return {
        "available": available,
        "reason": reason,
        "runtime": "llama-server" if binary else ("llama-cpp-python" if _module("llama_cpp") else ""),
        "binary": str(binary) if binary else "",
        "models": installed_models(),
        "server": server.status(),
    }
