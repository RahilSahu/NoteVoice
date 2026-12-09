#!/usr/bin/env bash
# NoteVoice.ai — one-command LOCAL run (no Docker, no cloud).
#
#   scripts/run-local.sh           engine + gateway on this machine only
#   scripts/run-local.sh --demo    same, but with the deterministic demo
#                                  engines: no model downloads, no weights,
#                                  no heavy Python extras
#   scripts/run-local.sh --check   check the toolchain only, start nothing
#   make local / make local-demo   the same, via the Makefile
#
# What it does:
#   * checks for cargo (Rust >= 1.88) and python3 (>= 3.10)
#   * creates engine/.venv if absent and installs the engine into it in
#     editable, minimal mode (base dependencies from engine/pyproject.toml
#     only — real model backends are opt-in extras, see docs/LOCAL.md)
#   * builds the Rust gateway in DEBUG mode (chosen for a fast first build;
#     for a release build use `make build` and run target/release yourself,
#     or see docs/DEPLOYMENT.md)
#   * starts the engine on 127.0.0.1:17494 and the gateway on
#     127.0.0.1:17493, both loopback-only, sharing a generated local token
#   * waits for the gateway /healthz, then prints the console URL
#
# Ctrl-C (SIGINT) stops both processes. Data lives in ./.notevoice-data
# (override with NOTEVOICE_DATA_DIR). The shared token is generated once,
# stored in <data dir>/engine-token with mode 600 and is NEVER printed.
# NOTEVOICE_REQUIRE_AUTH=false is set only because both binds are forced
# to loopback; this script refuses to start with a non-loopback bind.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MODE="run"
case "${1:-}" in
  "") ;;
  --demo)  MODE="demo" ;;
  --check) MODE="check" ;;
  -h|--help)
    sed -n '2,30p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
  *)
    echo "unknown argument: $1 (expected --demo, --check or --help)" >&2
    exit 2
    ;;
esac

ENGINE_HOST="127.0.0.1"
ENGINE_PORT="17494"
GATEWAY_HOST="127.0.0.1"
GATEWAY_PORT="17493"
DATA_DIR="${NOTEVOICE_DATA_DIR:-$ROOT/.notevoice-data}"
VENV="$ROOT/engine/.venv"
PY="$VENV/bin/python"

# ---------------------------------------------------------------- checks
missing=0

check_toolchain() {
  if command -v cargo >/dev/null 2>&1; then
    echo "  ok   cargo: $(cargo --version 2>/dev/null || echo found)"
  else
    echo "  FAIL cargo not found — the Rust gateway cannot be built." >&2
    echo "       Install Rust >= 1.88 (rust-version in Cargo.toml):" >&2
    echo "         curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
    echo "       then restart your shell (or run: source \"\$HOME/.cargo/env\")." >&2
    echo "       Alternatives: brew install rust   (macOS)" >&2
    echo "                     sudo apt install cargo   (Debian/Ubuntu — often older than 1.88, prefer rustup)" >&2
    missing=1
  fi

  if command -v python3 >/dev/null 2>&1; then
    echo "  ok   python3: $(python3 --version 2>&1)"
    if ! python3 -c 'import sys; sys.exit(0 if sys.version_info >= (3, 10) else 1)' 2>/dev/null; then
      echo "  FAIL python3 is older than 3.10 — the engine requires >= 3.10 (engine/pyproject.toml)." >&2
      missing=1
    fi
    if ! python3 -m venv --help >/dev/null 2>&1; then
      echo "  FAIL python3 venv module unavailable — install it:" >&2
      echo "         sudo apt install python3-venv   (Debian/Ubuntu)" >&2
      echo "         brew install python@3.12        (macOS)" >&2
      missing=1
    fi
  else
    echo "  FAIL python3 not found — the inference engine cannot run." >&2
    echo "       Install Python >= 3.10:" >&2
    echo "         sudo apt install python3 python3-venv   (Debian/Ubuntu)" >&2
    echo "         brew install python@3.12                (macOS)" >&2
    echo "         https://www.python.org/downloads/       (other platforms)" >&2
    missing=1
  fi

  if command -v curl >/dev/null 2>&1; then
    echo "  ok   curl: present (handy for probing /healthz yourself)"
  else
    echo "  note curl not found — not required; this script polls health with python3."
  fi
}

port_free() { # $1 = port; returns 0 if nothing is listening on 127.0.0.1:$1
  python3 - "$1" <<'PY'
import socket, sys
sock = socket.socket()
try:
    sock.bind(("127.0.0.1", int(sys.argv[1])))
except OSError:
    sys.exit(1)
finally:
    sock.close()
PY
}

echo "NoteVoice.ai local run — toolchain check"
check_toolchain

if [[ "$MODE" == "check" ]]; then
  if [[ -x "$PY" ]]; then
    echo "  ok   engine venv: present at engine/.venv"
  else
    echo "  note engine venv: not created yet (a normal run creates it)"
  fi
  for port in "$ENGINE_PORT" "$GATEWAY_PORT"; do
    if port_free "$port"; then
      echo "  ok   port $port: free"
    else
      echo "  FAIL port $port: already in use on 127.0.0.1" >&2
      missing=1
    fi
  done
  if [[ "$missing" -ne 0 ]]; then
    echo "check: FAILED — fix the items above, then re-run: scripts/run-local.sh --check" >&2
    exit 1
  fi
  echo "check: OK — nothing was started. Run it with: scripts/run-local.sh (or: scripts/run-local.sh --demo)"
  exit 0
fi

if [[ "$missing" -ne 0 ]]; then
  echo "cannot start: fix the toolchain items above first." >&2
  exit 1
fi

# ------------------------------------------------------- loopback safety
# REQUIRE_AUTH=false below is only safe because both processes are pinned
# to loopback. Refuse any inherited non-loopback bind instead of weakening
# that posture silently.
for var in NOTEVOICE_BIND NOTEVOICE_ENGINE_HOST; do
  value="${!var:-}"
  if [[ -n "$value" && "$value" != 127.0.0.1* && "$value" != localhost* && "$value" != ::1* && "$value" != "[::1]"* ]]; then
    echo "refusing to start: $var=$value is not loopback." >&2
    echo "This script runs with NOTEVOICE_REQUIRE_AUTH=false for local use only." >&2
    echo "For a network deployment use Docker/systemd instead — see docs/DEPLOYMENT.md." >&2
    exit 1
  fi
done

for port in "$ENGINE_PORT" "$GATEWAY_PORT"; do
  if ! port_free "$port"; then
    echo "port $port on 127.0.0.1 is already in use — is NoteVoice already running?" >&2
    echo "Stop the other process first (Ctrl-C in its terminal), then retry." >&2
    exit 1
  fi
done

# ------------------------------------------------------------------ venv
if [[ ! -x "$PY" ]]; then
  echo "creating engine virtualenv at engine/.venv …"
  python3 -m venv "$VENV"
fi

if ! "$PY" -c 'import notevoice_engine' >/dev/null 2>&1; then
  # Minimal, editable install: base dependencies from engine/pyproject.toml
  # only. Heavy model backends (kokoro, faster-whisper, scipy diarization)
  # are opt-in extras and are NEVER installed by this script — in --demo
  # mode that is the point (deterministic demo engines, no downloads), and
  # in normal mode you add them explicitly, see docs/LOCAL.md. An operator
  # may still request extras for a normal run, e.g.:
  #   NOTEVOICE_ENGINE_EXTRAS=whisper,kokoro scripts/run-local.sh
  extras="${NOTEVOICE_ENGINE_EXTRAS:-}"
  if [[ "$MODE" == "demo" ]]; then
    extras=""   # demo mode never installs heavy extras, even if requested
  fi
  "$VENV/bin/pip" install --quiet --upgrade pip
  if [[ -n "$extras" ]]; then
    echo "installing engine (editable, extras: $extras) …"
    "$VENV/bin/pip" install --quiet -e "engine[$extras]"
  else
    echo "installing engine (editable, minimal — no model extras) …"
    "$VENV/bin/pip" install --quiet -e engine
  fi
fi

# --------------------------------------------------------------- gateway
# Debug build on purpose: much faster to compile the first time. The
# gateway is a thin API/console layer, so debug performance is fine for
# local use; inference happens in the engine process.
echo "building gateway (debug) …"
cargo build --quiet -p notevoice-server
GATEWAY_BIN="$ROOT/target/debug/notevoice-server"
[[ -x "$GATEWAY_BIN" ]] || { echo "gateway binary missing after build: $GATEWAY_BIN" >&2; exit 1; }

# ------------------------------------------------------------------ env
mkdir -p "$DATA_DIR/logs" "$DATA_DIR/models"

TOKEN_FILE="$DATA_DIR/engine-token"
if [[ ! -s "$TOKEN_FILE" ]]; then
  # Shared gateway<->engine secret, generated once and kept on this machine.
  # It is stored under the data dir (mode 600) and never printed.
  umask 077
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32 > "$TOKEN_FILE"
  else
    python3 -c 'import secrets; print(secrets.token_hex(32))' > "$TOKEN_FILE"
  fi
fi
chmod 600 "$TOKEN_FILE" 2>/dev/null || true
ENGINE_TOKEN="$(tr -d '[:space:]' < "$TOKEN_FILE")"
[[ -n "$ENGINE_TOKEN" ]] || { echo "engine token file is empty: $TOKEN_FILE" >&2; exit 1; }

export NOTEVOICE_DATA_DIR="$DATA_DIR"
export NOTEVOICE_MODELS_DIR="${NOTEVOICE_MODELS_DIR:-$DATA_DIR/models}"
export NOTEVOICE_UI_DIR="$ROOT/ui"
export NOTEVOICE_ENGINE_HOST="$ENGINE_HOST"
export NOTEVOICE_ENGINE_PORT="$ENGINE_PORT"
export NOTEVOICE_ENGINE_URL="http://$ENGINE_HOST:$ENGINE_PORT"
export NOTEVOICE_BIND="$GATEWAY_HOST:$GATEWAY_PORT"
export NOTEVOICE_ENGINE_TOKEN="$ENGINE_TOKEN"
# Loopback only (enforced above), so no API key is required locally.
export NOTEVOICE_REQUIRE_AUTH="false"
export NOTEVOICE_SUMMARY_PROVIDER="${NOTEVOICE_SUMMARY_PROVIDER:-local}"

if [[ "$MODE" == "demo" ]]; then
  # Deterministic demo engines: fully offline, no model downloads, no
  # weights. Speech-shaped demo audio and placeholder transcripts — see
  # docs/LOCAL.md for what is real and what is a placeholder in this mode.
  export NOTEVOICE_ALLOW_MOCK="true"
  export NOTEVOICE_TTS_ENGINE="mock"
  echo "demo mode: demo TTS/STT engines, no model downloads, no heavy extras"
else
  export NOTEVOICE_ALLOW_MOCK="${NOTEVOICE_ALLOW_MOCK:-true}"
fi

# ----------------------------------------------------------------- start
ENGINE_PID=""
GATEWAY_PID=""
cleanup() {
  trap - INT TERM EXIT
  [[ -n "$GATEWAY_PID" ]] && kill "$GATEWAY_PID" 2>/dev/null || true
  [[ -n "$ENGINE_PID" ]] && kill "$ENGINE_PID" 2>/dev/null || true
  wait 2>/dev/null || true
  echo "NoteVoice stopped. Data kept in: $DATA_DIR"
}
trap cleanup INT TERM EXIT

wait_for_url() { # $1 = url, $2 = label, $3 = pid, $4 = log file
  for _ in $(seq 1 120); do
    if ! kill -0 "$3" 2>/dev/null; then
      echo "$2 exited during startup — last log lines:" >&2
      tail -n 30 "$4" >&2 || true
      exit 1
    fi
    if python3 - "$1" <<'PY' 2>/dev/null
import sys, urllib.request
try:
    with urllib.request.urlopen(sys.argv[1], timeout=2) as reply:
        sys.exit(0 if reply.status == 200 else 1)
except Exception:
    sys.exit(1)
PY
    then
      return 0
    fi
    sleep 0.25
  done
  echo "timed out waiting for $2 at $1 — last log lines:" >&2
  tail -n 30 "$4" >&2 || true
  exit 1
}

echo "starting engine on http://$ENGINE_HOST:$ENGINE_PORT …"
"$PY" -m notevoice_engine >"$DATA_DIR/logs/engine.log" 2>&1 &
ENGINE_PID=$!
wait_for_url "http://$ENGINE_HOST:$ENGINE_PORT/health" "engine" "$ENGINE_PID" "$DATA_DIR/logs/engine.log"
echo "engine ready"

echo "starting gateway on http://$GATEWAY_HOST:$GATEWAY_PORT …"
"$GATEWAY_BIN" >"$DATA_DIR/logs/gateway.log" 2>&1 &
GATEWAY_PID=$!
wait_for_url "http://$GATEWAY_HOST:$GATEWAY_PORT/healthz" "gateway" "$GATEWAY_PID" "$DATA_DIR/logs/gateway.log"

echo
echo "NoteVoice.ai is running locally (no Docker, no cloud):"
echo "  Console + API:  http://$GATEWAY_HOST:$GATEWAY_PORT"
echo "  Health:         http://$GATEWAY_HOST:$GATEWAY_PORT/healthz"
echo "  Data directory: $DATA_DIR"
echo "  Logs:           $DATA_DIR/logs/engine.log, $DATA_DIR/logs/gateway.log"
echo "  Engine token:   stored in $TOKEN_FILE (mode 600, not printed)"
echo
echo "Stop it with Ctrl-C in this terminal (stops both engine and gateway)."

# Keep the script in the foreground; Ctrl-C triggers the trap above.
wait "$GATEWAY_PID" "$ENGINE_PID"
