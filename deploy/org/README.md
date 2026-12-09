# NoteVoice organisation server

One NoteVoice server for a team or a whole company. Users open it in a browser
or connect the desktop app to it (see [`../endpoint`](../endpoint/README.md)).
Transcription, summaries and speech run on this server with open-source models.
Nothing goes to a cloud service unless an admin configures a cloud LLM, and
offline mode blocks even that.

```
 laptops / browsers / desktop app / MCP agents
                │ HTTPS 443
        ┌───────▼────────┐
        │ Caddy          │  TLS (internal CA, ACME or your certificate), HSTS,
        └───────┬────────┘  security headers, key-scrubbed access logs
                │ frontend network
        ┌───────▼────────┐
        │ gateway        │  API, console, MCP, OpenAI-compatible /v1, auth,
        └───────┬────────┘  per-user isolation, audit log, retention
                │ backend network (token-authenticated)
        ┌───────▼────────┐   ┌──────────────┐
        │ engine         │   │ backup       │ nightly SQLite snapshot + files
        └────────────────┘   └──────────────┘
```

## Requirements

| | Minimum | Recommended for 50+ users |
| --- | --- | --- |
| CPU | 4 cores | 16+ cores, or an NVIDIA GPU for transcription |
| RAM | 8 GB | 32 GB |
| Disk | 20 GB | 200 GB (recordings, models, backups) |
| OS | Linux with Docker 24+ and Compose v2 | Ubuntu 22.04/24.04, RHEL 9 |

## Install

```bash
cd deploy/org
./install.sh --domain notevoice.corp.example            # internal CA
./install.sh --domain notevoice.corp.example --tls acme --email it@corp.example
./install.sh --domain notevoice.corp.example --tls files   # certs/notevoice.crt + .key
```

The installer writes `.env` with generated secrets (mode 600), builds the image,
starts everything, installs the `light` starter models and prints the admin key.
Use `--tier balanced` or `--tier best` on larger servers, or `--tier none` if the
server is offline.

### Internal CA

With `--tls internal`, Caddy issues the certificate from its own root. The
installer saves that root as `notevoice-root-ca.crt`. Deploy it to user
machines through GPO, Intune or MDM (the Windows endpoint script can import it),
so browsers and the desktop app trust the server.

## Users

Every person gets their own API key. The key's name is their identity:

```bash
docker compose exec gateway notevoice keys create priya@corp.example            # write access
docker compose exec gateway notevoice keys create auditor@corp.example --scope read
docker compose exec gateway notevoice keys create ops@corp.example --scope admin
docker compose exec gateway notevoice keys                                      # list
docker compose exec gateway notevoice keys revoke <id>
```

With `NOTEVOICE_ISOLATE_USERS=true` (the default here), each user sees only the
meetings, captures, voices, stories, calendar and dubbing projects they created:

- A request for another user's item gets **404**, the same answer as a missing
  item, so ids cannot be probed.
- Cloned voices are personal. Nobody else can speak with them.
- Built-in voices are shared and read-only, except for admins.
- Searches, the action tracker, live events and MCP tools are scoped the same way.
- Admin keys see everything (for support and compliance export). Org-wide
  statistics, system info and host presence data are admin-only.

To rotate a key, create a new one with the same name and revoke the old one.
The user's data follows the name. Revoking a key never deletes data.

| Scope | Can |
| --- | --- |
| `read` | view own data, download exports |
| `write` | + record, transcribe, summarise, clone own voices, dub |
| `admin` | + all users' data, keys, settings, models, offline mode, audit log |

## Models

```bash
docker compose exec gateway notevoice models list
docker compose exec gateway notevoice models pull whisper-cpp-large-v3-turbo-q5_0
docker compose exec gateway notevoice setup --tier balanced
docker compose exec gateway notevoice offline on        # block all downloads and cloud LLMs
```

Every model download is checked against checksums pinned in the catalogue.
Other options for getting models onto the server:

- **Internal mirror:** set `NOTEVOICE_HF_ENDPOINT` to your Artifactory, Nexus or
  hf-mirror.
- **Air-gapped:** export a model pack from a connected machine and import it in
  Models → Packs. Or build the image with the models inside it:
  `NOTEVOICE_PRELOAD=balanced docker compose build`.

## Corporate proxy and TLS inspection

Put the inspection root CA in `./ca/corp-root.pem`, then set these in `.env`:

```
HTTPS_PROXY=http://proxy.corp.example:3128
NOTEVOICE_EXTRA_CA_FILE=/ca/corp-root.pem
```

To build the image behind the same proxy:

```bash
docker build --build-arg HTTPS_PROXY=http://proxy.corp.example:3128 \
  --secret id=corp_ca,src=ca/corp-root.pem \
  --build-arg PYTHON_IMAGE=registry.corp.example/python:3.12-slim \
  -t notevoice:0.3.0 ../..
```

## GPU

With an NVIDIA GPU, faster-whisper models run on CUDA automatically:

```bash
NOTEVOICE_ENGINE_EXTRAS=local,gpu docker compose -f docker-compose.yml -f docker-compose.gpu.yml build
docker compose -f docker-compose.yml -f docker-compose.gpu.yml up -d
```

## Backups and restore

The `backup` container writes `backups/notevoice-<UTC time>.tar.gz` every night
at `NOTEVOICE_BACKUP_AT`. Each archive holds a consistent database snapshot
(integrity-checked) plus voices, recordings, generated audio, stories and dubs.
Archives are kept for `NOTEVOICE_BACKUP_DAYS` days. Models are not backed up;
they re-install with verified checksums.

```bash
docker compose run --rm backup python /app/backup.py                     # back up now
docker compose stop gateway engine
docker compose run --rm backup python /app/backup.py --restore /backups/notevoice-20261209T023000Z.tar.gz
docker compose start engine gateway
```

## Operations

| Task | Command |
| --- | --- |
| Health | `docker compose exec gateway notevoice doctor` |
| Logs (JSON) | `docker compose logs -f gateway engine` |
| Metrics (Prometheus) | `GET /api/v1/metrics` with a `read` key (request counters only, no user data) |
| Audit log | `GET /api/v1/audit` with an admin key, or Settings → Audit in the console |
| Update | `git pull && docker compose build && docker compose up -d` (schema migrates automatically) |
| Retention | `NOTEVOICE_RETENTION_DAYS=90` deletes meetings, captures and generated audio older than 90 days |

## Hardening in this stack

- Only Caddy publishes ports. The gateway and engine sit on private networks,
  and the engine requires a shared token.
- App containers run as uid 10001 with a read-only root filesystem, every
  Linux capability dropped, `no-new-privileges`, PID and memory limits, and
  bounded logs.
- Every request needs a key. Keys are stored as hashes. On GET requests a key
  in `?token=` is accepted only for media links, and Caddy removes it from
  access logs.
- Login throttling uses the real client IP: the gateway reads
  `X-Forwarded-For` only from the trusted proxy networks.
- Secret settings are masked in API responses. Admin-only routes cover keys,
  audit, settings, models and offline mode.
