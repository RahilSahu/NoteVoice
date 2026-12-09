#!/bin/sh
# NoteVoice.ai container entrypoint (runs under tini).
#
#   all      engine + gateway in one container  (docker run quick start)
#   engine   inference service only             (Compose / Kubernetes)
#   gateway  API + console only                 (Compose / Kubernetes)
#   <cmd>    any other command is executed unchanged (e.g. `notevoice keys`)
#
# In `all` mode the engine starts as a child and the gateway replaces the
# shell, so the gateway is the container's main process: `docker stop` sends
# SIGTERM straight to it and its drain-before-exit path runs. If the engine
# dies it is restarted; the gateway reports "degraded" meanwhile.
set -eu

GATEWAY=notevoice-server
ENGINE_PKG=notevoice_engine

# Corporate / TLS-inspecting proxy CA (NOTEVOICE_EXTRA_CA_FILE or the
# `corp_ca` secret), so model downloads and cloud LLM calls verify.
if [ -r /usr/local/bin/notevoice-trust-ca ]; then
  # shellcheck disable=SC1091
  . /usr/local/bin/notevoice-trust-ca
fi

# NVIDIA runtime libraries from the `gpu` extra (pip wheels) for CTranslate2.
gpu_libs() {
  [ -n "${NOTEVOICE_NO_GPU_LIBS:-}" ] && return 0
  nv_libs=$(python - <<'PY' 2>/dev/null || true
import glob, os, site
dirs = []
for root in site.getsitepackages():
    dirs += sorted(glob.glob(os.path.join(root, "nvidia", "*", "lib")))
print(":".join(dirs))
PY
)
  if [ -n "$nv_libs" ]; then
    export LD_LIBRARY_PATH="${nv_libs}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  fi
}

# Models baked into the image (NOTEVOICE_PRELOAD) seed an empty volume once.
seed_models() {
  seed=/opt/notevoice/seed-models
  target="${NOTEVOICE_MODELS_DIR:-/data/models}"
  if [ -d "$seed/.hub" ] && [ ! -e "$target/.hub/.seeded" ]; then
    mkdir -p "$target"
    cp -rn "$seed/." "$target/" 2>/dev/null || cp -r "$seed/." "$target/"
    : > "$target/.hub/.seeded"
    echo "notevoice: installed bundled models into $target" >&2
  fi
}

case "${1:-all}" in
  all)
    seed_models
    gpu_libs
    : "${NOTEVOICE_ENGINE_PORT:=17494}"
    export NOTEVOICE_ENGINE_PORT
    export NOTEVOICE_ENGINE_HOST="${NOTEVOICE_ENGINE_HOST:-127.0.0.1}"
    export NOTEVOICE_ENGINE_URL="${NOTEVOICE_ENGINE_URL:-http://127.0.0.1:${NOTEVOICE_ENGINE_PORT}}"
    echo "notevoice: engine on ${NOTEVOICE_ENGINE_HOST}:${NOTEVOICE_ENGINE_PORT}; gateway on ${NOTEVOICE_BIND:-0.0.0.0:17493}" >&2
    if [ -z "${NOTEVOICE_API_KEY:-}${NOTEVOICE_API_KEYS:-}" ]; then
      echo "notevoice: no NOTEVOICE_API_KEY set — only clients on this container's loopback are trusted;" >&2
      echo "notevoice: set NOTEVOICE_API_KEY (docker run -e NOTEVOICE_API_KEY=…) to use the console from your browser" >&2
    fi
    # Restart the engine if it crashes; a clean exit (status 0) ends the loop.
    (
      while :; do
        status=0
        python -m "$ENGINE_PKG" || status=$?
        [ "$status" -eq 0 ] && break
        echo "notevoice: engine exited with status $status — restarting in 3s" >&2
        sleep 3
      done
    ) &
    exec "$GATEWAY"
    ;;
  engine)
    seed_models
    gpu_libs
    exec python -m "$ENGINE_PKG"
    ;;
  gateway)
    exec "$GATEWAY"
    ;;
  *)
    exec "$@"
    ;;
esac
