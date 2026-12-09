"""Network policy: offline (airplane) mode and download permission.

Offline mode is a hard switch. While it is on, the model hub refuses every
download, cloud LLM providers are refused, and the Hugging Face / Transformers
libraries are told to stay offline (``HF_HUB_OFFLINE`` and friends), so even a
third-party engine cannot reach the network on its own.

State lives in ``<data_dir>/hub/policy.json``. Two environment variables lock
it for operators who manage hosts centrally:

* ``NOTEVOICE_OFFLINE=1`` forces offline mode on (the console cannot turn it off).
* ``NOTEVOICE_ALLOW_MODEL_DOWNLOAD=0`` forbids downloads while still allowing
  local imports (model packs, folder scans). ``=1`` keeps its old meaning.
"""

from __future__ import annotations

import json
import os
import threading
from pathlib import Path

from ..config import settings

_OFFLINE_ENV = ("HF_HUB_OFFLINE", "TRANSFORMERS_OFFLINE", "HF_DATASETS_OFFLINE")
_lock = threading.Lock()


class OfflineError(PermissionError):
    """Raised when an action needs the network and offline mode forbids it."""


def _flag(name: str) -> bool | None:
    raw = os.environ.get(name)
    if raw is None or not raw.strip():
        return None
    return raw.strip().lower() in {"1", "true", "yes", "on"}


def _state_file() -> Path:
    return settings.data_dir / "hub" / "policy.json"


def _read() -> dict:
    try:
        return json.loads(_state_file().read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def _write(state: dict) -> None:
    path = _state_file()
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(state, indent=2), encoding="utf-8")
    tmp.replace(path)


def offline_locked() -> bool:
    return _flag("NOTEVOICE_OFFLINE") is True


def downloads_locked() -> bool:
    return _flag("NOTEVOICE_ALLOW_MODEL_DOWNLOAD") is False


def is_offline() -> bool:
    if offline_locked():
        return True
    return bool(_read().get("offline", False))


def downloads_allowed() -> bool:
    return not is_offline() and not downloads_locked()


def set_offline(value: bool) -> dict:
    if offline_locked() and not value:
        raise OfflineError("offline mode is locked on by NOTEVOICE_OFFLINE=1 on this host")
    with _lock:
        state = _read()
        state["offline"] = bool(value)
        _write(state)
    apply_env()
    return status()


def apply_env() -> None:
    """Mirror offline mode into the env vars third-party loaders honour."""
    if is_offline():
        for name in _OFFLINE_ENV:
            os.environ[name] = "1"
    else:
        for name in _OFFLINE_ENV:
            # Only clear what we set; an operator's own export stays.
            if os.environ.get(name) == "1" and not _flag(f"NOTEVOICE_KEEP_{name}"):
                os.environ.pop(name, None)


def require_network(purpose: str) -> None:
    if is_offline():
        raise OfflineError(
            f"offline mode is on — {purpose} needs the network. Turn offline mode off in "
            "Settings → Models, or import the files from a model pack instead."
        )


def require_download() -> None:
    require_network("downloading a model")
    if downloads_locked():
        raise OfflineError(
            "downloads are disabled on this host (NOTEVOICE_ALLOW_MODEL_DOWNLOAD=0); "
            "import a model pack or copy the files into the models folder"
        )


def hf_endpoint() -> str:
    endpoint = (
        os.environ.get("NOTEVOICE_HF_ENDPOINT", "").strip()
        or os.environ.get("HF_ENDPOINT", "").strip()
        or "https://huggingface.co"
    )
    return endpoint.rstrip("/")


def hf_token() -> str:
    return (os.environ.get("NOTEVOICE_HF_TOKEN", "") or os.environ.get("HF_TOKEN", "")).strip()


def status() -> dict:
    return {
        "offline": is_offline(),
        "offline_locked": offline_locked(),
        "downloads_allowed": downloads_allowed(),
        "downloads_locked": downloads_locked(),
        "hf_endpoint": hf_endpoint(),
        "hf_token_configured": bool(hf_token()),
        "proxy": bool(os.environ.get("HTTPS_PROXY") or os.environ.get("https_proxy")),
    }
