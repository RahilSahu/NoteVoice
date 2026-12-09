#!/usr/bin/env bash
# Starts the Python engine, waits for it, then runs the gateway in the
# foreground. Ctrl-C stops both.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export NOTEVOICE_DATA_DIR="${NOTEVOICE_DATA_DIR:-$HOME/.local/share/notevoice}"
export NOTEVOICE_ENGINE_URL="${NOTEVOICE_ENGINE_URL:-http://127.0.0.1:17494}"
export NOTEVOICE_BIND="${NOTEVOICE_BIND:-127.0.0.1:17493}"
mkdir -p "$NOTEVOICE_DATA_DIR"

if [[ ! -x engine/.venv/bin/python ]]; then
  echo "engine venv missing — run 'make setup' first" >&2
  exit 1
fi

engine/.venv/bin/python -m notevoice_engine &
ENGINE_PID=$!
cleanup() {
  kill "$ENGINE_PID" 2>/dev/null || true
  wait "$ENGINE_PID" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

echo "engine starting on ${NOTEVOICE_ENGINE_URL}…"
for _ in $(seq 1 80); do
  if curl -sf "${NOTEVOICE_ENGINE_URL}/health" >/dev/null 2>&1; then
    echo "engine ready"
    break
  fi
  sleep 0.25
done

echo "gateway: http://${NOTEVOICE_BIND}"
echo "console: http://${NOTEVOICE_BIND}/"
exec cargo run --quiet -p notevoice-server
