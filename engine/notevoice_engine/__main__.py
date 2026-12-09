"""Runs the inference engine with uvicorn."""

from __future__ import annotations

import logging
import os
import sys
import threading

import uvicorn

from .config import settings


def _exit_with_parent() -> None:
    """Exit when the launching app goes away (its stdin pipe closes).

    The desktop app holds the write end of our stdin; when it quits, crashes
    or is killed, the read below returns EOF and the engine stops too.
    """

    def watch() -> None:
        try:
            while sys.stdin.buffer.read(4096):
                pass
        except (OSError, ValueError):
            pass
        logging.getLogger("notevoice.engine").info("parent closed stdin — exiting")
        os._exit(0)

    threading.Thread(target=watch, name="parent-watch", daemon=True).start()


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    if settings.host not in {"127.0.0.1", "::1", "localhost"} and not settings.token:
        raise SystemExit(
            "refusing to bind a non-loopback address without NOTEVOICE_ENGINE_TOKEN"
        )
    settings.models_dir.mkdir(parents=True, exist_ok=True)
    if os.environ.get("NOTEVOICE_EXIT_WITH_PARENT") == "1" and sys.stdin is not None:
        _exit_with_parent()
    # Imported here (not by string) so frozen builds (PyInstaller) include it.
    from .app import app

    uvicorn.run(
        app,
        host=settings.host,
        port=settings.port,
        log_level="info",
        access_log=False,
    )


if __name__ == "__main__":
    main()
