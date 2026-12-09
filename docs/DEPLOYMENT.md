# Deployment

| Shape | Where to start |
| --- | --- |
| Company / team server (HTTPS, per-user isolation, backups) | [deploy/org/README.md](../deploy/org/README.md) |
| Employee laptops (Windows app connected by policy, or Docker) | [deploy/endpoint/README.md](../deploy/endpoint/README.md) |
| One container with everything | [README → Run with Docker](../README.md#run-with-docker) |
| Desktop app | [DESKTOP.md](DESKTOP.md) |

The rest of this page covers running from source, systemd services and
reverse proxies by hand.

## Requirements

| Component | Version | Notes |
| --- | --- | --- |
| Rust | stable (1.88+) | gateway + CLI |
| Python | 3.10+ | engine |
| C++ toolchain | C++17, CMake 3.16+ | audio core |
| OS | Linux, macOS | Windows works for the stack; browser capture needs HTTPS/localhost |

GPU is optional. Each engine picks its own device; the gateway and C++ core are
CPU-only and tiny.

## From source

```bash
make setup     # native core + Python venv + editable install
make dev       # engine :17494, gateway :17493
```

`make dev` keeps both processes in the foreground and stops the engine when the
gateway exits. For a service install, run them separately.

`notevoice-server` handles `SIGTERM`/`SIGINT` by draining in-flight requests
before exit, which is what `docker stop`, systemd and Kubernetes expect.
`GET /healthz` returns `200` only while the database answers; a `degraded`
payload comes back as `503` so orchestrators restart or alert instead of routing
traffic to a broken store. Use `/healthz?deep=true` to include the engine probe.

Retention (`NOTEVOICE_RETENTION_DAYS`) is enforced, not advisory: a pass runs at
startup and every six hours and deletes older meetings (with their segments and
summaries), finished generations, captures and their audio files.

## Configuration

All settings are environment variables (see `.env.example`).

| Variable | Default | Meaning |
| --- | --- | --- |
| `NOTEVOICE_BIND` | `127.0.0.1:17493` | Gateway listen address |
| `NOTEVOICE_DATA_DIR` | `~/.local/share/notevoice` | Database, audio, samples |
| `NOTEVOICE_UI_DIR` | `./ui` | Static console |
| `NOTEVOICE_ENGINE_URL` | `http://127.0.0.1:17494` | Engine base URL |
| `NOTEVOICE_ENGINE_TOKEN` | empty | Shared token for engine calls |
| `NOTEVOICE_REQUIRE_AUTH` | `false` | Require API keys for every request |
| `NOTEVOICE_API_KEY` | empty | Bootstrap key (stored hashed) |
| `NOTEVOICE_API_KEYS` | empty | `name:secret:scope|scope` list |
| `NOTEVOICE_CORS_ORIGINS` | empty | Extra allowed browser origins |
| `NOTEVOICE_TTS_ENGINE` | `kokoro` | Default TTS engine |
| `NOTEVOICE_STT_MODEL` | `whisper-base` | Default STT model |
| `NOTEVOICE_SUMMARY_PROVIDER` | `local` | `local`, `ollama`, `openai-compatible` |
| `NOTEVOICE_RETENTION_DAYS` | `0` | Prune meetings/captures/audio older than this; 0 keeps everything |
| `NOTEVOICE_MAX_UPLOAD_MB` | `512` | Upload ceiling |
| `NOTEVOICE_REQUEST_TIMEOUT_SECS` | `600` | Per-request deadline; `504` when exceeded, `0` disables (SSE is always exempt) |
| `NOTEVOICE_MAX_CONCURRENCY` | `2` | Engine admission gate: heavy inference jobs allowed at once; extra callers get `503` + `Retry-After` |
| `NOTEVOICE_LOG_FORMAT` | text | `json` emits one JSON object per line for log shippers |
| `NOTEVOICE_ENGINE_EXTRAS` | empty | Build-time: Python extras baked into the image (`whisper,kokoro,diarization`) |
| `NOTEVOICE_ENGINE_MEM` / `_GATEWAY_MEM` | `8g` / `1g` | Compose memory ceilings |
| `NOTEVOICE_TLS_HOST` / `_TLS_PORT` | `notevoice.localhost` / `8443` | Compose `tls` profile (Caddy) |
| `COMPOSE_PROFILES` | empty | Compose: start `llm` / `tls` without extra flags |
| `NOTEVOICE_TELEMETRY` | `false` | Reserved; nothing is collected either way |
| `NOTEVOICE_ALLOW_MOCK` | `true` | Use demo engines when real ones are missing |
| `NOTEVOICE_MODELS_DIR` | `~/.local/share/notevoice/models` | Engine weights |
| `NOTEVOICE_ENGINE_HOST` / `_PORT` | `127.0.0.1` / `17494` | Engine bind |
| `NOTEVOICE_OLLAMA_URL` / `_MODEL` | `http://127.0.0.1:11434` / `qwen2.5:3b` | Local LLM |
| `NOTEVOICE_OPENAI_BASE_URL` / `_MODEL` / `_API_KEY` | local vLLM/llama.cpp | OpenAI-compatible |
| `NOTEVOICE_WHISPER_CPP` | `whisper-cli` | whisper.cpp binary |
| `NOTEVOICE_PIPER_BIN` / `_MODEL` | `piper` / first `.onnx` | Piper TTS |
| `NOTEVOICE_NATIVE_LIB` | auto | Path to `libnotevoice_audio.so` |

## Observability

- **Correlation:** every response carries `x-request-id` (an incoming sane id is
  echoed) and `x-response-time-ms`; the same id appears in the request log span.
- **Metrics:** `GET /api/v1/metrics` (Prometheus text, `read` scope) exports
  `notevoice_requests_total`, `notevoice_responses_total{status}`, inflight
  requests, auth failures, request timeouts, and storage gauges.
- **Probes:** `/healthz` and `/readyz` return `503` when the database is
  unreadable or the process is draining; `?deep=true` adds the engine probe.
- **Logs:** set `NOTEVOICE_LOG_FORMAT=json` for journald/Loki/CloudWatch. 5xx
  responses carry a `reference` that matches the log line.

```yaml
# prometheus.yml
scrape_configs:
  - job_name: notevoice
    authorization:
      credentials: nv_your_read_key
    static_configs:
      - targets: ["127.0.0.1:17493"]
    metrics_path: /api/v1/metrics
```

## Docker

One image, two containers for production and one container for a quick start.
The Docker files can be checked without a Docker daemon:

```bash
make docker-check     # static checks + entrypoint simulation
```

### Quick start — one command

```bash
./scripts/docker-up.sh
```

It copies `.env.example` to `.env` with a random engine token and API key
(`chmod 600`), builds the image, starts the stack and waits for `/healthz`, then
prints the console URL and the key. Re-running keeps your existing `.env`.
Pass `--no-build`, `--profile llm`, `--profile tls` or `--down`.

Manual equivalent:

```bash
cp .env.example .env      # set NOTEVOICE_ENGINE_TOKEN: openssl rand -hex 32
docker compose up -d --build
docker compose logs -f gateway
```

Open <http://127.0.0.1:17493>.

### Quick start — one container

The image defaults to `all`, so the smallest deployment is a single container
with a single volume:

```bash
docker build -t notevoice:local .
docker run -d --name notevoice \
  -p 127.0.0.1:17493:17493 \
  -v notevoice-data:/data \
  -e NOTEVOICE_ENGINE_TOKEN="$(openssl rand -hex 32)" \
  notevoice:local
```

`make docker-run` runs the same in the foreground. For orchestrators that want
one process per container, the entrypoint takes a role:

```bash
docker run … notevoice:local gateway   # API + console only
docker run … notevoice:local engine    # inference only
docker run … notevoice:local all       # default: both
```

In `all` mode the engine is a child and the gateway replaces the entrypoint, so
`docker stop` delivers `SIGTERM` to the process that drains in-flight requests.

### What Compose provides

| Concern | Setting |
| --- | --- |
| Startup order | gateway starts only once the engine's `/health` is healthy |
| Isolation | `cap_drop: ALL`, `no-new-privileges`, `pids_limit: 512`, `init: true` |
| Log volume | `json-file`, 10 MB × 3 files per container |
| Memory ceilings | `NOTEVOICE_ENGINE_MEM` (8g), `NOTEVOICE_GATEWAY_MEM` (1g) |
| Shutdown | `stop_grace_period: 30s`, `restart: unless-stopped` |
| Data | one `notevoice-data` volume at `/data` |
| Network | only the gateway is published, on `127.0.0.1`; engine has no host port |
| Optional LLM | `--profile llm` starts Ollama on the internal network |
| Optional HTTPS | `--profile tls` starts Caddy with a local CA |

### Profiles

```bash
docker compose --profile llm up -d        # then: docker compose exec ollama ollama pull qwen2.5:3b
docker compose --profile tls up -d        # https://notevoice.localhost:8443
NOTEVOICE_TLS_HOST=notevoice.lan docker compose --profile tls up -d
COMPOSE_PROFILES=llm,tls docker compose up -d    # or set COMPOSE_PROFILES in .env
```

The TLS profile uses a Caddy internal CA, so certificates are trusted only after
importing that CA. For certificates from your own authority, mount them and
replace `tls internal` in [`docker/Caddyfile`](../docker/Caddyfile) with
`tls /certs/notevoice.pem /certs/notevoice.key`.

### Model backends

The default image is CPU-only and small. Bake optional Python backends in at
build time:

```bash
NOTEVOICE_ENGINE_EXTRAS=whisper,kokoro docker compose build
docker build --build-arg NOTEVOICE_ENGINE_EXTRAS=whisper,kokoro -t notevoice:models .
```

For GPU inference, start from an NVIDIA/CUDA base image, install the same extras
and keep the same entrypoint and role commands (`all`, `engine`, `gateway`); the
gateway and the C++ core never need a GPU.

### Operations

```bash
docker compose ps                        # state + health
docker compose logs -f gateway           # follow
docker compose exec gateway notevoice doctor      # engines and models
docker compose exec gateway notevoice meetings    # the CLI, inside the container
```

Backups from the host — the volume is an ordinary filesystem and `backup.py` is
standard-library only:

```bash
docker run --rm \
  -v notevoice-data:/data \
  -v "$PWD/backups":/backups \
  -v "$PWD/scripts":/scripts:ro \
  python:3.12-slim python /scripts/backup.py \
    --data /data --out /backups/nv-$(date +%F).tar.gz
```

Upgrading a Compose install: `docker compose build && docker compose up -d`.
The schema version and drain-aware probes described above work unchanged.

### Docker troubleshooting

| Symptom | Fix |
| --- | --- |
| `set NOTEVOICE_ENGINE_TOKEN in .env` | Compose refuses to start without the shared token; run `scripts/docker-up.sh` or set it by hand |
| Gateway unhealthy, engine healthy | `docker compose logs gateway`; check `NOTEVOICE_ENGINE_URL=http://engine:17494` still matches the service name |
| 401 in the console | `NOTEVOICE_REQUIRE_AUTH=true` needs the key from `.env`; paste `NOTEVOICE_API_KEY` |
| Microphone does nothing | Containers have no host audio device; record in the browser at `http://127.0.0.1:17493` (a secure context) |
| First build is slow | The Rust dependency layer is cached; rebuilds after code edits take seconds |
| `no space left on device` | Logs are capped at 30 MB per container; check `docker system df` and prune other images |

## TLS reverse proxy

The gateway speaks plain HTTP on loopback. Terminate TLS in front:

**Caddy**

```caddy
notevoice.internal {
  reverse_proxy 127.0.0.1:17493
  encode gzip
}
```

**nginx**

```nginx
server {
  listen 443 ssl http2;
  server_name notevoice.internal;
  ssl_certificate     /etc/ssl/certs/notevoice.pem;
  ssl_certificate_key /etc/ssl/private/notevoice.key;
  client_max_body_size 1g;
  location / {
    proxy_pass http://127.0.0.1:17493;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_buffering off;   # SSE
    proxy_read_timeout 900s;
  }
}
```

Then set `NOTEVOICE_REQUIRE_AUTH=true` and hand out keys per team.

## systemd

```ini
# /etc/systemd/system/notevoice-engine.service
[Unit]
Description=NoteVoice engine
After=network.target

[Service]
User=notevoice
WorkingDirectory=/opt/notevoice
EnvironmentFile=/etc/notevoice.env
ExecStart=/opt/notevoice/engine/.venv/bin/python -m notevoice_engine
Restart=always
NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ReadWritePaths=/var/lib/notevoice

[Install]
WantedBy=multi-user.target
```

```ini
# /etc/systemd/system/notevoice-gateway.service
[Unit]
Description=NoteVoice gateway
After=notevoice-engine.service
Requires=notevoice-engine.service

[Service]
User=notevoice
EnvironmentFile=/etc/notevoice.env
ExecStart=/usr/local/bin/notevoice-server
Restart=always
NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ReadWritePaths=/var/lib/notevoice

[Install]
WantedBy=multi-user.target
```

`/etc/notevoice.env` with `chmod 600`:

```sh
NOTEVOICE_DATA_DIR=/var/lib/notevoice
NOTEVOICE_REQUIRE_AUTH=true
NOTEVOICE_ENGINE_TOKEN=change-me-long-random
NOTEVOICE_BIND=127.0.0.1:17493
```

## Models

| Need | Install |
| --- | --- |
| Whisper (whisper.cpp) | `brew install whisper-cpp` or build; put `ggml-*.bin` in `$MODELS_DIR` |
| Whisper (Python) | `pip install 'notevoice-engine[whisper]'` |
| Kokoro voices | `pip install 'notevoice-engine[kokoro]'` |
| Piper | binary + `.onnx` + `.json` voice files |
| Summaries | `ollama pull qwen2.5:3b`, then `NOTEVOICE_SUMMARY_PROVIDER=ollama` |

Check availability at any time: `notevoice doctor` or **Settings → Local engines**.

## Backup and restore

The gateway can keep running: the script uses SQLite's online backup API, so the
snapshot includes the WAL and is consistent while writers are active.

```bash
python3 scripts/backup.py --data /var/lib/notevoice --out /backups/nv-$(date +%F).tar.gz
python3 scripts/backup.py --verify /backups/nv-$(date +%F).tar.gz
```

The archive contains `notevoice.db`, `manifest.json` (schema version, row counts,
SHA-256 of the snapshot), and the `audio/`, `recordings/` and `voices/` folders.
`--verify` re-checks the checksum, `PRAGMA quick_check` and the schema version
without restoring anything. A tampered or truncated archive fails verification
with a non-zero exit code, so it can gate a cron job.

Manual equivalent (offline):

```bash
systemctl stop notevoice-gateway
sqlite3 /var/lib/notevoice/notevoice.db ".backup /tmp/notevoice.db"
tar -C /var/lib -czf notevoice-$(date +%F).tar.gz notevoice
systemctl start notevoice-gateway
```

Restore by extracting over an empty directory and starting the services. There
is no migration to run by hand: tables are created on first start and the file
is stamped with `PRAGMA user_version`.

## Upgrading

1. Back up the data directory (`scripts/backup.py`).
2. Rebuild (`make build`, `docker compose build`) and restart.
3. Additive schema changes apply automatically and bump `PRAGMA user_version`.
   A database written by a newer build is refused at startup with a clear
   error instead of being modified; downgrades are not supported.
4. `/healthz` reports the schema version in use, so a fleet can be checked
   after a rollout.

## Multi-user guidance

The community edition is single-tenant: one data directory, shared by everyone
who can reach the port. For teams, either run one instance per team (cheapest,
strongest isolation) or front the gateway with an SSO proxy and per-team keys.
Speaker labels, meeting ownership and per-user quotas are not modelled yet —
plan instance-per-team until they are.
