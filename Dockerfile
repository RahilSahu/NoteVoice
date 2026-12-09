# syntax=docker/dockerfile:1.7
# NoteVoice.ai — one image for every deployment:
#
#   docker run … notevoice              engine + gateway in one container ("all")
#   deploy/org/docker-compose.yml       organisation server: TLS, per-user keys, backups
#   deploy/endpoint/docker-compose.yml  one workstation, loopback only, offline
#   docker run … notevoice gateway      a single role (Kubernetes, Nomad, …)
#
# Build options (all optional):
#   --build-arg NOTEVOICE_ENGINE_EXTRAS=local,llm   runtimes to install (default: local)
#   --build-arg NOTEVOICE_PRELOAD=light             bake models into the image for
#                                                   air-gapped sites (a tier — light,
#                                                   balanced, best — or model ids)
#   --build-arg PYTHON_IMAGE=registry.corp/python:3.12-slim   use an internal
#   --build-arg RUST_IMAGE=… --build-arg UBUNTU_IMAGE=…      registry or mirror
#   --secret id=corp_ca,src=corp-root.pem           trust a TLS-inspecting proxy
#   --build-arg HTTPS_PROXY=http://proxy.corp:3128  build behind a proxy

ARG UBUNTU_IMAGE=ubuntu:24.04
ARG RUST_IMAGE=rust:1-slim-bookworm
ARG PYTHON_IMAGE=python:3.12-slim

# ------------------------------------------------------------- native core
FROM ${UBUNTU_IMAGE} AS native
ARG DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake g++ make \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY native ./native
RUN cmake -S native -B native/build -DCMAKE_BUILD_TYPE=Release \
 && cmake --build native/build -j"$(nproc)"

# ---------------------------------------------------------------- gateway
FROM ${RUST_IMAGE} AS gateway
WORKDIR /src
COPY --chmod=0644 docker/trust-ca.sh /usr/local/bin/notevoice-trust-ca

# Layer cache: compile the ~200 dependency crates against stub sources first.
# Editing Rust code then rebuilds only the three workspace crates instead of
# the whole dependency graph.
COPY Cargo.toml Cargo.lock ./
COPY crates/notevoice-core/Cargo.toml ./crates/notevoice-core/Cargo.toml
COPY crates/notevoice-server/Cargo.toml ./crates/notevoice-server/Cargo.toml
COPY crates/notevoice-cli/Cargo.toml ./crates/notevoice-cli/Cargo.toml
RUN --mount=type=secret,id=corp_ca,required=false \
    . /usr/local/bin/notevoice-trust-ca \
 && mkdir -p crates/notevoice-core/src crates/notevoice-server/src crates/notevoice-cli/src \
 && : > crates/notevoice-core/src/lib.rs \
 && echo 'fn main() {}' > crates/notevoice-server/src/main.rs \
 && echo 'fn main() {}' > crates/notevoice-cli/src/main.rs \
 && cargo build --release --locked -p notevoice-server -p notevoice-cli

COPY crates ./crates
RUN touch crates/notevoice-core/src/lib.rs crates/notevoice-server/src/main.rs crates/notevoice-cli/src/main.rs \
 && cargo build --release --locked --offline -p notevoice-server -p notevoice-cli \
 && strip target/release/notevoice-server target/release/notevoice

# ---------------------------------------------------------------- runtime
FROM ${PYTHON_IMAGE} AS runtime

ARG VERSION=0.3.0
ARG NOTEVOICE_ENGINE_EXTRAS="local"
ARG NOTEVOICE_PRELOAD=""

LABEL org.opencontainers.image.title="NoteVoice.ai" \
      org.opencontainers.image.description="Private, local meeting notes, transcription and voice studio" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.source="https://github.com/notevoice-ai/notevoice"

RUN apt-get update \
 && apt-get install -y --no-install-recommends libgomp1 ca-certificates ffmpeg tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --create-home --uid 10001 notevoice

COPY --chmod=0644 docker/trust-ca.sh /usr/local/bin/notevoice-trust-ca
WORKDIR /app
COPY engine/pyproject.toml ./engine/pyproject.toml
COPY engine/notevoice_engine ./engine/notevoice_engine
RUN --mount=type=secret,id=corp_ca,required=false \
    . /usr/local/bin/notevoice-trust-ca \
 && if [ -n "$NOTEVOICE_ENGINE_EXTRAS" ]; then \
      pip install --no-cache-dir "./engine[${NOTEVOICE_ENGINE_EXTRAS}]"; \
    else \
      pip install --no-cache-dir ./engine; \
    fi

# Optional: models baked into the image (verified against the catalogue's
# pinned checksums). The entrypoint copies them into /data/models on first
# start, so the volume — not the image — stays the source of truth.
RUN --mount=type=secret,id=corp_ca,required=false \
    . /usr/local/bin/notevoice-trust-ca \
 && mkdir -p /opt/notevoice/seed-models \
 && if [ -n "$NOTEVOICE_PRELOAD" ]; then \
      NOTEVOICE_DATA_DIR=/tmp/preload python -m notevoice_engine.hub.preload \
        --dest /opt/notevoice/seed-models $(echo "$NOTEVOICE_PRELOAD" | tr ',' ' ') \
      && rm -rf /tmp/preload; \
    fi

COPY --from=gateway /src/target/release/notevoice-server /usr/local/bin/notevoice-server
COPY --from=gateway /src/target/release/notevoice /usr/local/bin/notevoice
COPY --from=native /src/native/build/libnotevoice_audio.so /usr/local/lib/libnotevoice_audio.so
COPY --chown=notevoice:notevoice ui ./ui
COPY --chmod=0755 docker/entrypoint.sh /usr/local/bin/notevoice-entrypoint
RUN ldconfig

# The slim runtime has no curl: probe with python, which is already installed.
HEALTHCHECK --interval=20s --timeout=5s --start-period=30s --retries=5 \
  CMD python -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:17493/healthz', timeout=3)" || exit 1

# NOTEVOICE_ALLOW_MOCK=false: with no model installed a request fails with a
# clear "install a model" error instead of returning placeholder audio/text.
ENV NOTEVOICE_DATA_DIR=/data \
    NOTEVOICE_UI_DIR=/app/ui \
    NOTEVOICE_NATIVE_LIB=/usr/local/lib/libnotevoice_audio.so \
    NOTEVOICE_MODELS_DIR=/data/models \
    NOTEVOICE_BIND=0.0.0.0:17493 \
    NOTEVOICE_ENGINE_URL=http://127.0.0.1:17494 \
    NOTEVOICE_ENGINE_HOST=127.0.0.1 \
    NOTEVOICE_ENGINE_PORT=17494 \
    NOTEVOICE_ALLOW_MOCK=false \
    PYTHONUNBUFFERED=1 \
    PYTHONDONTWRITEBYTECODE=1

RUN mkdir -p /data && chown -R notevoice:notevoice /data
USER notevoice
VOLUME ["/data"]
EXPOSE 17493
STOPSIGNAL SIGTERM

ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/notevoice-entrypoint"]
CMD ["all"]
