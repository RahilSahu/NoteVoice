# NoteVoice.ai

**Private meeting intelligence and a local voice studio in one deployable stack.**

NoteVoice.ai records meetings, transcribes them on your own hardware, writes the
summary, exports the minutes, clones voices and speaks text back — with **no
cloud dependency, no telemetry and no outbound network calls**. It is built for
teams that cannot send meeting audio or transcripts to a vendor: defence, legal,
healthcare, finance, and anyone with a GDPR or data-sovereignty obligation.

It unifies the two strongest open-source projects in this space —
[Voicebox](https://github.com/jamiepine/voicebox) (voice cloning, TTS, dictation,
MCP agent voice) and [Meetily](https://github.com/Zackriya-Solutions/meetily)
(meeting capture, local transcription, local summaries) — into one coherent,
self-hosted product implemented in **C++17**, **Rust** and **Python**, with a
vanilla-JS console that needs no build step and loads nothing from the network.

```
┌──────────────────────────────────────────────────────────────────────┐
│  Browser console  (vanilla JS, no build step, no CDN, no fonts)      │
└───────────────┬──────────────────────────────────────────────────────┘
                │ HTTP + SSE on loopback (or your private network)
┌───────────────▼──────────────────────────────────────────────────────┐
│  Rust gateway  (axum)                                                │
│  REST API · MCP server · SQLite store · serial TTS queue · exports   │
│  scoped API keys · audit log · SSE progress · CSP/security headers   │
└───────┬───────────────────────────────────────┬──────────────────────┘
        │ local inference requests              │
┌───────▼───────────────────────┐   ┌───────────▼──────────────────────┐
│  Python engine (FastAPI)      │   │  C++ audio core                  │
│  TTS engines · Whisper STT    │   │  resampling · VAD · ducking mix  │
│  diarization · effects · LLM  │   │  WAV I/O · streaming capture CLI │
│  chunking · summaries         │   │  (ctypes + native CLI)           │
└───────────────────────────────┘   └──────────────────────────────────┘
```

- **Version:** 0.3.0 · **License:** MIT · **Status:** working monorepo (see
  [Status and honest limitations](#status-and-honest-limitations))
- **Default addresses:** console + API `http://127.0.0.1:17493`, engine
  `http://127.0.0.1:17494` (loopback only)
- **Data directory:** `~/.local/share/notevoice` (Linux/macOS),
  `%LOCALAPPDATA%\NoteVoice` (Windows), `/data` (Docker)

---

## Ways to run it

| You want | Use | Guide |
| --- | --- | --- |
| The app on a Windows PC | `NoteVoice_0.3.0_x64-setup.exe` (per-user, no admin) | [docs/DESKTOP.md](docs/DESKTOP.md) |
| The app on macOS / Linux | `.dmg` / `.deb` / `.AppImage` from the release workflow | [docs/DESKTOP.md](docs/DESKTOP.md) |
| One server for the whole company | `deploy/org` — HTTPS, per-user keys and isolation, backups | [deploy/org/README.md](deploy/org/README.md) |
| Laptops using that server | the Windows app + `Install-NoteVoiceEndpoint.ps1`, or a browser | [deploy/endpoint/README.md](deploy/endpoint/README.md) |
| One container with everything | `docker run -p 127.0.0.1:17493:17493 -e NOTEVOICE_API_KEY=… notevoice:0.3.0` | [Run with Docker](#run-with-docker) |
| Hack on it | `make deps-local && make local` | [docs/LOCAL.md](docs/LOCAL.md) |

---

## What's new in 0.3.0

- **Model hub and offline mode.** 231 open models (Whisper, Parakeet, Kokoro,
  190 Piper voices in 58 languages, Qwen3-TTS, Chatterbox, local LLMs), each
  pinned to an exact revision and checksum. Downloads resume after
  interruption. Also: mirror support, model packs for air-gapped machines,
  disk accounting, and one switch that blocks every download and cloud call.
- **Desktop app (Tauri 2).** Windows installer (cross-built and verified),
  macOS and Linux bundles. Tray, global `Ctrl+Shift+Space` dictation into any
  app, meeting-app detection, start at login. The engine runs as a private
  child process that exits with the app.
- **Organisation server and endpoints.** `deploy/org` is a hardened Docker
  stack: Caddy TLS, mandatory keys, **per-user data isolation**, nightly
  backups, GPU option, corporate proxy and CA support. Windows endpoints
  connect to it by policy (GPO/Intune) through organisation-server mode.
- **Voicebox 0.7.x parity:** dubbing (translate, re-voice, mix, export MP4),
  MP3/M4B/FLAC/Opus export, SRT/VTT, voice-design starting points, an
  OpenAI-compatible STT/TTS/voices API, first-run setup, readiness checks,
  and Markdown-aware agent speech.
- **Meetily parity:** meeting-app detection, offline `.ics` calendar,
  crash-safe recording recovery, microphone picker, cross-meeting action
  tracker, speaker rename, transcript translation, and a bring-your-own LLM
  (local llama.cpp, Ollama, OpenAI-compatible, cloud).
- **Security:** admin scope, secrets masked in responses, DNS-rebinding and
  cross-site request protection on keyless loopback, PII/secret redaction,
  trusted-proxy client IPs, and IDOR-safe per-user routes.

Details: [CHANGELOG.md](CHANGELOG.md) ·
upgrading from 0.2: [docs/UPGRADE-0.3.0.md](docs/UPGRADE-0.3.0.md) ·
parity matrix: [docs/FEATURES.md](docs/FEATURES.md).

---

## Contents

1. [Ways to run it](#ways-to-run-it) · [What's new in 0.3.0](#whats-new-in-030)
1. [What this project is](#what-this-project-is)
2. [What was built — feature by feature](#what-was-built--feature-by-feature)
3. [How it was built](#how-it-was-built)
4. [Repository layout](#repository-layout)
5. [Quick start (Linux / macOS)](#quick-start-linux--macos)
6. [Quick start (Windows)](#quick-start-windows)
7. [Run with Docker](#run-with-docker)
8. [Keys and authentication — everything you need](#keys-and-authentication--everything-you-need)
9. [Configuration reference](#configuration-reference)
10. [Using the product](#using-the-product)
11. [Installing real models and engines](#installing-real-models-and-engines)
12. [CLI reference](#cli-reference)
13. [API and MCP](#api-and-mcp)
14. [Testing and verification](#testing-and-verification)
15. [Production readiness](#production-readiness)
16. [Security and privacy posture](#security-and-privacy-posture)
17. [Troubleshooting](#troubleshooting)
18. [Status and honest limitations](#status-and-honest-limitations)
19. [Packaging and distribution (zip)](#packaging-and-distribution-zip)
20. [License and attribution](#license-and-attribution)

---

## What this project is

One locally hosted application with three jobs:

| Job | What it does |
| --- | --- |
| **Meetings** | Records mic + system audio in the browser, transcribes locally (Whisper), identifies speakers, writes a summary with action items, exports minutes as Markdown/PDF/DOCX/…, and answers questions about the transcript. |
| **Voice studio** | Six TTS engine adapters plus an offline demo engine, voice cloning from a few seconds of audio, multi-sample profiles, 20 seeded presets, effects chains, unlimited-length synthesis, versioned generations, a multi-track story editor, and model management. |
| **Dictation & agent voice** | `notevoice dictate` records push-to-talk, transcribes, cleans up fillers and pastes into the focused app; an MCP server lets an AI agent speak, transcribe and search your meetings. |

Everything runs on the machine that owns the data. There is no account, no
licence server, no upload, no analytics, no crash reporting and no model
download unless an operator explicitly turns it on.

---

## What was built — feature by feature

### Meetings

- Browser recording at 16 kHz mono WAV through WebAudio (no plug-in, no server
  audio device needed).
- **Microphone + system audio in one take.** Share a tab/screen *with audio* and
  both streams are mixed locally (WebAudio gain nodes + a live level meter);
  the C++ ducked mixer is used for server-side/native capture paths.
- **Live captions.** 2-second chunks are streamed to the engine (WebSocket
  `/stt/stream` or HTTP `/stt/chunk`), partial lines appear while you talk, and
  every recognised line is persisted immediately, so a crash never loses the
  transcript that was already on screen.
- **Ask this meeting.** Grounded Q&A over one transcript with citations — a
  deterministic extractive reader by default, or a local LLM when configured.
- Import existing audio and re-transcribe with a different model.
- Transcription engines: `whisper.cpp` (GGML), `faster-whisper`, Parakeet ONNX,
  and a deterministic offline demo transcriber.
- **Speaker identification** ("who said what") by on-device acoustic clustering.
- Editable, timestamped transcript lines (edit or delete any line in place).
- Meetily-style meeting view: **Summary / Transcript / Notes** tabs plus a
  persistent "Ask this meeting" panel.
- Six summary templates (standard, standup, client call, interview, retro,
  one-on-one) produced by an offline extractor or by Ollama / any local
  OpenAI-compatible server. Action items detect owner and due date.
- **Eight export formats:** Markdown, text, SRT, WebVTT, JSON, self-contained
  HTML, and **PDF** and **DOCX** generated natively (no LibreOffice, no
  external converters).
- System-audio capture through the OS loopback recorder (`parec`, `pw-record`,
  `arecord`, ffmpeg avfoundation, or an operator-supplied WASAPI helper), with
  automatic backend detection.
- Full-text search across titles, notes and transcripts.

### Voice studio

- Six TTS engine adapters — **Kokoro, Piper, Chatterbox, Qwen3-TTS, TADA,
  LuxTTS** — plus a deterministic offline demo engine so every workflow is
  testable before weights are installed.
- Zero-shot voice cloning from a few seconds of reference audio.
- **Multi-sample profiles:** any number of reference clips per voice, merged
  into one conditioning clip at synthesis time.
- 20 seeded preset voices across 12 languages; portable profile import/export
  with the sample embedded.
- Per-voice personas, applied as a rewrite step before synthesis.
- Effects: gain, low/high-pass, telephone, delay, reverb, chorus, compression,
  ring-mod, pitch — ten kinds, seven presets.
- Unlimited length: sentence-aware chunking (abbreviation-, CJK- and
  `[tag]`-aware) with equal-power crossfades.
- Generation versions: new takes, effect variants, favourites, provenance.
- Asynchronous serial queue with SSE progress, retry and crash recovery
  (`running` rows are marked failed on restart and can be retried).
- **Stories:** a multi-track timeline for dialogue, podcasts and narrative;
  clips are synthesised locally and rendered into one mixed WAV.
- **Model management:** inventory with install hints, disk accounting, opt-in
  downloads, and unload-without-deleting — all from Settings.

### Dictation & agent voice

- **Global dictation:** `notevoice dictate` (one-shot or `--listen` daemon)
  records, transcribes, strips fillers and pastes into the focused application
  via `wtype`/`xdotool`/`osascript`/clipboard. Bind it to a key through a FIFO.
- Captures: replay in the console, re-transcribe, refine, edit, promote to a
  meeting, speak back.
- **MCP server** at `POST /mcp` (JSON-RPC 2.0): seven tools — speak, transcribe,
  list captures, list profiles, search meetings, summarise, get transcript.
- **CLI:** `notevoice doctor | info | meetings | transcript | summarize | export |
  tts | transcribe | captures | search | keys | chat | dictate`.

### Console

- Warm, light workspace with an optional dark theme, matching Meetily's feel.
- `⌘K` / `Ctrl-K` command palette over the full-text archive.
- Two-pane meeting detail, hero dashboard, live stats, toasts, skeletons,
  empty states, and an "unlock" screen when authentication is enabled.
- No build step, no bundler, no external fonts or assets. A strict CSP is
  enforced by the gateway (`script-src 'self'`, `frame-ancestors 'none'`, …).

### Operations

- Scoped, hashed API keys; loopback-trust mode for single-user desktops.
- Audit log, enforced retention, storage statistics, DB-aware health checks.
- **Prometheus metrics** at `/api/v1/metrics`: request/status counters, inflight
  requests, auth failures, timeouts, storage gauges — authenticated with a
  `read` key.
- **Correlation ids:** every response has `x-request-id` (incoming sane ids are
  echoed) and `x-response-time-ms`; 5xx bodies carry a matching reference.
- **Request budget:** one deadline per request (`NOTEVOICE_REQUEST_TIMEOUT_SECS`,
  default 600 s) returning `504` instead of hanging; SSE streams are exempt.
- **Engine backpressure:** heavy inference jobs are limited by
  `NOTEVOICE_MAX_CONCURRENCY`; extra callers get `503` + `Retry-After` while live
  captions stay responsive.
- **Drain-aware probes:** `/healthz` and `/readyz` report `503` while shutting
  down, so load balancers stop sending traffic before the process exits.
- **Online backups:** `scripts/backup.py` snapshots a live database and verifies
  checksum, `quick_check` and schema version.
- **Schema versioning:** the store is stamped with `PRAGMA user_version` and
  refuses a file written by a newer release.
- **Container delivery:** one role-aware image (`all` in a single container, or
  `engine` + `gateway` as separate containers), a Compose stack with health-gated
  startup, `cap_drop: ALL`, `no-new-privileges`, PID and memory ceilings, rotated
  logs, optional Ollama (`llm`) and optional Caddy TLS (`tls`) profiles, a
  one-command launcher (`scripts/docker-up.sh`) and a daemon-free Docker test
  suite (`scripts/check-docker.py`). Structured JSON logs
  (`NOTEVOICE_LOG_FORMAT=json`) and a CI pipeline that builds and boots the
  container.
- Graceful shutdown on `SIGTERM`/`SIGINT`.

---

## How it was built

This is an **original re-implementation**, not a copy-paste of the two upstream
repositories. Both upstreams are Next.js + Tauri desktop apps; dropping their
source into a C++/Rust/Python stack was not possible, so the feature surface was
rebuilt natively and the API shapes were kept familiar.

The work happened in this order:

1. **Feature inventory.** Read both upstream repositories and wrote
   [`docs/FEATURES.md`](docs/FEATURES.md): every feature, and whether it is
   implemented (**Yes**), implemented behind a local model/binary (**Adapter**),
   or deliberately absent (**No**, with the gap named).
2. **Split by strength, not fashion.**
   - **C++ (`native/`)** for real-time audio work: a lock-free SPSC ring buffer,
     a 32-tap Kaiser-windowed sinc resampler, an adaptive energy VAD with
     hysteresis and hangover, a ducked mic+system mixer with a soft-knee
     limiter, WAV I/O for 16/24/32-bit PCM and float32, OS capture shims, a
     streaming CLI, and a stable C ABI. The Python engine loads it through
     `ctypes` and falls back to NumPy when the library is missing.
   - **Rust (`crates/`)** for the gateway and storage: axum HTTP, SQLite (WAL,
     foreign keys, cascade deletes), a serial generation queue backed by the
     database, SSE, exports, key hashing, audit, MCP, and a scriptable CLI.
     `notevoice-core` is transport-free so it can be tested without a server.
   - **Python (`engine/`)** for inference glue: FastAPI, TTS/STT provider
     adapters with explicit availability reasons, streaming ASR sessions,
     diarization, DSP effects, chunking, refinement, summaries, meeting chat and
     the model inventory.
3. **One console, no build step.** Vanilla HTML/CSS/JS so the product ships as
   static files the gateway serves, with no Node toolchain at runtime and no
   network assets that could leak a request.
4. **Test-first wiring of the whole loop.** Every subsystem got tests as it was
   written: C++ unit tests, Rust unit + store + HTTP integration tests, Python
   pytest suites, a UI markup check, and an 88-step end-to-end smoke script that
   boots both services on temporary ports and exercises the real API.
5. **Hardening pass.** Fixed and improved: CSPRNG key generation, exact-host
   CORS, constant-time token comparison, opaque 5xx responses, query-key write
   rejection, body ceilings, settings caps, auth throttling, SQLite busy
   timeout, negative `LIMIT` clamping, removal of a 512 MB buffer clone,
   implemented retention pruning, added CSP and security headers, JSON 404s for
   unknown API routes, graceful shutdown, and DB-aware `/healthz`.
6. **Packaging.** A source-complete zip (`dist/notevoice-ai-0.3.0.zip`) with the
   README, docs, scripts and every source file — no build output, no virtualenv,
   no caches.

Design decisions worth knowing:

| Decision | Why |
| --- | --- |
| Loopback bind by default | Privacy is the default posture, never a setting to remember. |
| Loopback trust unless `NOTEVOICE_REQUIRE_AUTH=true` | A single-user desktop should not need a key to talk to itself. |
| Gateway does not link the C++ core | Audio belongs to the audio process; the gateway stays small, portable and testable. |
| SQLite + WAV on a plain directory | Backup is `cp -r`; there is no proprietary store or hidden state. |
| Demo engines ship enabled | The entire product is exercisable on an air-gapped machine before any weights are installed. |
| Exports render from the database | Minutes and transcripts still export while the engine is down. |
| Retention is enforced, not documented | A pass runs at startup and every six hours. |
| One image, role-aware entrypoint | `all`, `engine` and `gateway` from the same tested image: one container to try it, two to run it. |

---

## Repository layout

| Path | Language | Responsibility |
| --- | --- | --- |
| `native/` | C++17 | Ring buffer, resampler, VAD, ducked mic+system mixer, WAV I/O, OS capture shims, streaming CLI, C ABI |
| `crates/notevoice-core/` | Rust | Config, SQLite store, models, PCM mixing, stories, PDF + DOCX writers, engine client, exports, serial queue, key hashing, events |
| `crates/notevoice-server/` | Rust | axum gateway: REST, SSE, MCP, static UI, auth, security headers, retention, shutdown |
| `crates/notevoice-cli/` | Rust | `notevoice` CLI (doctor, meetings, TTS, dictation, …) |
| `engine/` | Python | FastAPI inference service: TTS/STT providers, streaming ASR, meeting chat, model admin, diarization, effects, chunking, refinement, summaries |
| `ui/` | HTML/CSS/JS | Local console: design-token stylesheet, eight views, command palette, both themes, Markdown-rendered summaries (no build step, no external assets) |
| `upstream/` | TypeScript / Python / Rust | **Unmodified** MIT source copies of [meetily](upstream/meetily) and [voicebox](upstream/voicebox) for reference; never built (see [upstream/README.md](upstream/README.md)) |
| `scripts/` | Bash / Python / PowerShell | `dev.sh`, `smoke.sh`, `check-ui.mjs`, `check-docker.py`, `docker-up.sh`, `backup.py` (online backup + verify), `windows/setup.ps1`, `windows/dev.ps1` |
| `.github/workflows/` | YAML | CI: C++ core, Rust tests + clippy, pytest, console checks, end-to-end smoke, Docker file checks, container build + boot |
| `docs/` | Markdown | [Architecture](docs/ARCHITECTURE.md), [features](docs/FEATURES.md), [security](docs/SECURITY.md), [deployment](docs/DEPLOYMENT.md), [API](docs/API.md), [MCP](docs/MCP.md), [capture](docs/CAPTURE.md), [dictation](docs/DICTATION.md), [Windows](docs/WINDOWS.md) |
| `Dockerfile`, `docker-compose.yml`, `docker/` | — | One image with a role-aware entrypoint; Compose with health gating, log rotation, limits, optional Ollama and optional Caddy TLS |
| `Makefile` | — | `setup`, `dev`, `test`, `smoke`, `build`, `docker-*`, `doctor`, `clean` |

---

## Upstream sources (copied in full)

Both projects this product is built from are included **complete and unmodified**
under `upstream/`, so every feature can be checked against the original:

| Directory | Upstream | Commit | Licence |
| --- | --- | --- | --- |
| [`upstream/meetily/`](upstream/meetily) | Zackriya-Solutions/meetily | `2166bc6` | MIT — `upstream/meetily/LICENSE.md` |
| [`upstream/voicebox/`](upstream/voicebox) | jamiepine/voicebox | `9c300bf` | MIT — `upstream/voicebox/LICENSE` |

That is 1359 files: Meetily's FastAPI backend, Next.js/Tauri frontend and docs,
and Voicebox's Rust backend, React app, web client and Tauri shell. They are
reference implementations, not build inputs — `make`, `cargo`, `pip` and Docker
never read them (`.dockerignore` excludes the folder), so they cost archive size
rather than build time. The mapping from each upstream area to the NoteVoice
implementation is in [upstream/README.md](upstream/README.md).

### How the console mixes both

The console is one warm, keyboard-driven app that takes the best of each:

- **From Meetily:** the workspace shell — fixed sidebar, meeting archive,
transcript with speakers and timestamps, summary/notes tabs, export menu.
- **From Voicebox:** the voice studio — voice grid with personas and reference
samples, effects presets, takes, favourites, and a story timeline.
- **Better in both directions:** one design-token stylesheet (4 px spacing scale,
unified 36 px control height, tabular numbers, two themes), a command palette
(`Ctrl/⌘ K`), Markdown-rendered summaries, skeleton loading, skip-link and
focus-visible rings, and no horizontal overflow at any width down to 360 px.

---

## Quick start (Linux / macOS)

### 1. Prerequisites

| Requirement | Version | Check |
| --- | --- | --- |
| Rust (stable) | 1.88+ | `cargo --version` |
| Python | 3.10+ | `python3 --version` |
| CMake | 3.16+ | `cmake --version` |
| C++ compiler | C++17 | `c++ --version` |

Install Rust if needed:

```bash
curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
. "$HOME/.cargo/env"
```

Optional extras: `ffmpeg` (macOS dictation), `parec`/`arecord` (Linux loopback),
`ollama` (better summaries), `wtype`/`xdotool` (Linux dictation paste).

### 2. Build and run

```bash
make setup     # C++ core + Python venv + editable install of the engine
make dev       # engine on :17494, gateway on :17493 (Ctrl-C stops both)
```

Open **<http://127.0.0.1:17493>**. That's it — no key is needed in the default
loopback-trust configuration, and the demo engines make every screen usable
before you install a single model.

Data lives in `~/.local/share/notevoice`; override with `NOTEVOICE_DATA_DIR`.

### 3. Verify the install

```bash
make doctor    # gateway + engine + data dir
make test      # C++ tests, cargo tests, pytest, console checks
make smoke     # 88-step end-to-end run on temporary ports
```

### 4. Run as separate processes (services, servers)

```bash
# terminal 1 — engine
cd engine && .venv/bin/python -m notevoice_engine

# terminal 2 — gateway (release binary)
cargo build --workspace --release
./target/release/notevoice-server

# or install both
cargo install --path crates/notevoice-server
cargo install --path crates/notevoice-cli
```

`systemd` units, TLS reverse-proxy configs (Caddy/nginx), GPU notes and
backup/restore are in [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md).

---

## Quick start (Windows)

Requirements: **Rust** with the MSVC toolchain, **Visual Studio Build Tools**
(C++ workload), **CMake**, **Python 3.10+**:

```powershell
winget install Rustlang.Rustup
winget install Kitware.CMake
winget install Python.Python.3.12
winget install Microsoft.VisualStudio.2022.BuildTools
```

Then, from the repository root:

```powershell
.\scripts\windows\setup.ps1   # C++ DLL, engine venv, release binaries
.\scripts\windows\dev.ps1     # engine :17494 + gateway :17493, opens the console
```

Data lives in `%LOCALAPPDATA%\NoteVoice`.

Windows specifics:

- **Dictation** records through ffmpeg's DirectShow device (install
  `winget install Gyan.FFmpeg`); the first audio device is auto-selected. Bind
  a key to `notevoice dictate` with AutoHotkey for a global hotkey.
- **System audio** needs an operator-supplied WASAPI loopback recorder via
  `--capture-cmd` / `NOTEVOICE_CAPTURE_CMD` (or an ffmpeg virtual-cable
  device). The browser's "share a tab with audio" path works without it.
- **Microphone in the browser** requires `http://127.0.0.1` or HTTPS. If you
  expose the console on a LAN address, put TLS in front of it.

Full guide: [docs/WINDOWS.md](docs/WINDOWS.md).

---

## Run with Docker

One image (`Dockerfile`) serves every shape. The default image carries the
offline runtimes: whisper.cpp, faster-whisper, Parakeet, Kokoro, Piper and
ffmpeg. Models are installed from Models, preloaded at build time, or imported
as a pack.

### A. Everything in one container

```bash
docker build -t notevoice:0.3.0 .
docker run -d --name notevoice -p 127.0.0.1:17493:17493 \
  -e NOTEVOICE_API_KEY="$(openssl rand -hex 24)" -v notevoice-data:/data notevoice:0.3.0
```

Open <http://127.0.0.1:17493> and sign in with the key. Requests reach the
container through Docker's network, not loopback, so a key is required. The
engine is restarted if it crashes, and `tini` reaps processes.

### B. Organisation server

```bash
cd deploy/org && ./install.sh --domain notevoice.corp.example
```

This runs Caddy (HTTPS) in front of the gateway, engine and backups, with
per-user keys and isolation, a read-only root filesystem and trusted-proxy
client IPs. Full guide: [deploy/org/README.md](deploy/org/README.md).

### C. A single workstation

`deploy/endpoint/docker-compose.yml` (Linux, loopback-only, no key) or
`docker-compose.desktop.yml` (Docker Desktop). See
[deploy/endpoint/README.md](deploy/endpoint/README.md).

### D. Compose for development (root `docker-compose.yml`)

```bash
./scripts/docker-up.sh            # generates .env, builds, starts, prints the key
docker compose --profile llm up -d
```

### Build options

| Build arg / secret | Purpose |
| --- | --- |
| `NOTEVOICE_ENGINE_EXTRAS=local,gpu` | add CUDA 12 / cuDNN 9 for faster-whisper on NVIDIA |
| `NOTEVOICE_PRELOAD=light` | bake verified models into the image (air-gapped sites) |
| `PYTHON_IMAGE`, `RUST_IMAGE`, `UBUNTU_IMAGE` | base images from an internal registry or mirror |
| `--secret id=corp_ca,src=root.pem` + `HTTPS_PROXY` | build behind a TLS-inspecting proxy |

At runtime, `NOTEVOICE_EXTRA_CA_FILE=/path/root.pem` adds a corporate root
for model downloads. Check the Docker files without a daemon with
`make docker-check`: it simulates the entrypoint and checks the compose
files, the Caddyfile and that every variable is documented.

---

## Keys and authentication — everything you need

There are **two different secrets** in this product, and one of them you usually
do not need at all. Read this table first:

| Secret | What it protects | Who needs it | Where it comes from |
| --- | --- | --- | --- |
| **Gateway API key** (`nv_…`) | The HTTP API and console, when `NOTEVOICE_REQUIRE_AUTH=true` | Browsers, CLI, MCP clients, scripts, CI | Created by you — in the console, via `POST /api/v1/keys`, or `NOTEVOICE_API_KEY` |
| **Engine token** (any long random string) | The internal gateway→engine channel | Only the two server processes | You generate one with `openssl rand -hex 32` |

**There are no cloud API keys.** No OpenAI, Anthropic, Deepgram or ElevenLabs
account is involved anywhere. If you configure a local OpenAI-compatible server
(vLLM, llama.cpp server) you can put any placeholder in its key field; it never
leaves your network.

### Case A — Desktop / single user (default): no key needed

The gateway binds `127.0.0.1:17493` and trusts requests that arrive over
loopback. `NOTEVOICE_REQUIRE_AUTH` defaults to `false`, so:

```bash
open http://127.0.0.1:17493          # console just works
curl localhost:17493/healthz         # no header needed
notevoice meetings                   # no token needed
```

This is the intended mode for one person on one machine. Keep the bind on
`127.0.0.1` and you are done — skip the rest of this section.

### Case B — Require a key (LAN, Docker, shared server, reverse proxy)

Turn authentication on:

```bash
export NOTEVOICE_REQUIRE_AUTH=true
export NOTEVOICE_API_KEY="$(openssl rand -hex 16)"   # the bootstrap key
```

A bootstrap key may be any string; the gateway hashes it into SQLite on first
start and never stores the plaintext. Keys you create later in the UI always
look like `nv_<32 hex chars>`.

> **Exposing the port without authentication is a configuration error.** Set
> `NOTEVOICE_BIND=127.0.0.1:17493` (default) or `NOTEVOICE_REQUIRE_AUTH=true`
> before you put this behind a proxy.

#### 1. Generate an engine token (always, even without auth)

The gateway and engine share a token so nothing else on the machine can call the
inference service:

```bash
openssl rand -hex 32
# → e.g. 4f1c…  (64 chars)
```

Put the **same** value in both processes:

```bash
export NOTEVOICE_ENGINE_TOKEN=4f1c…      # gateway
export NOTEVOICE_ENGINE_TOKEN=4f1c…      # engine (same shell or .env for Docker)
```

Leave it empty only for pure local experiments; with auth enabled the engine
rejects unauthenticated calls.

#### 2. Get your gateway key — four ways

**a) From the environment (fastest, good for Docker/CI).** Whatever you put in
`NOTEVOICE_API_KEY` *is* the key. Use it directly:

```bash
curl -H "Authorization: Bearer $NOTEVOICE_API_KEY" \
     localhost:17493/api/v1/meetings
```

**b) From the console (recommended for people).** Start with auth on, open
<http://127.0.0.1:17493>; the console shows **"This gateway needs an API key"**.
Paste the bootstrap key once — it is kept in that browser's `localStorage`
(`notevoice_token`) and sent as a bearer token on every request. You can change
or clear it under **Settings → Session API key → Forget key**.

**c) Create a scoped key in Settings (recommended for teams).**
Settings → **API keys** → name it (`laptop-alice`, `ci-export`, `agent-mcp`),
choose scopes, and press create. The secret is shown **exactly once** — copy it
then; only its SHA-256 hash is stored. Equivalent API call:

```bash
# requires an existing admin/bootstrap key
curl -s -X POST localhost:17493/api/v1/keys \
  -H "Authorization: Bearer $NOTEVOICE_API_KEY" \
  -H 'content-type: application/json' \
  -d '{"name":"ci-export","scopes":["read"]}'
# → {"key":{…},"secret":"nv_1f9c…"}      <-- copy the secret now
```

**d) From the environment as a list (fleet/automation).**

```bash
export NOTEVOICE_API_KEYS='ci:nv_aaa…:read,ops:nv_bbb…:read|write'
#                          name:secret:scope|scope,name:secret:scope
```

List keys any time (never returns secrets):

```bash
notevoice keys
curl -s -H "Authorization: Bearer $NOTEVOICE_API_KEY" localhost:17493/api/v1/keys
```

Delete a key:

```bash
curl -X DELETE -H "Authorization: Bearer $NOTEVOICE_API_KEY" \
     localhost:17493/api/v1/keys/<id>
```

The last remaining key cannot be deleted while `NOTEVOICE_REQUIRE_AUTH=true`
(the API returns `409`), so you cannot lock yourself out by accident.

#### 3. Scopes

| Scope | Allows |
| --- | --- |
| `read` | All `GET`/`HEAD` endpoints, SSE streams, audio playback |
| `write` | Everything above plus `POST`/`PATCH`/`DELETE` (create meetings, TTS, keys, settings) |
| `*` | Both (the bootstrap key always gets `*`) |

A key with only `read` receives `403` on mutations. Keys travel in
`Authorization: Bearer <key>` or `X-API-Key: <key>`. For `GET`/`HEAD` only,
`?token=` / `?key=` is also accepted, because `EventSource` and `<audio>` cannot
set headers; **write requests with a query-string key are rejected** so secrets
never end up in proxy logs.

#### 4. How to use a key in each client

```bash
# console: paste it on the unlock screen, or Settings → Session API key

# curl
curl -H "Authorization: Bearer nv_1f9c…" localhost:17493/api/v1/meetings

# CLI
export NOTEVOICE_API_KEY=nv_1f9c…
notevoice doctor
# or per call: notevoice --token nv_1f9c… meetings

# MCP (Claude Code / Cursor / Cline)
claude mcp add notevoice --transport http \
  --url http://127.0.0.1:17493/mcp \
  --header "Authorization: Bearer nv_1f9c…"
```

#### 5. If you lose the key

- **Bootstrap key:** it lives in your environment (`NOTEVOICE_API_KEY`) or in
  `.env`. `grep NOTEVOICE_API_KEY .env`. The plaintext is not recoverable from
  the database.
- **UI-created key:** secrets are hashed and cannot be recovered. Create a new
  one. If you are locked out of the console entirely, start the gateway once
  with `NOTEVOICE_REQUIRE_AUTH=false` (loopback only), open the console, create a
  fresh key, then turn auth back on.
- **Engine token:** just set a new value in both processes and restart both.

#### 6. Quick auth sanity check

```bash
# with auth on, this must be 401
curl -i localhost:17493/api/v1/meetings
# and this must be 200
curl -i -H "Authorization: Bearer $NOTEVOICE_API_KEY" localhost:17493/api/v1/meetings
```

Twenty failed attempts per peer per minute return `429`; the counter clears on
success.

---

## Configuration reference

Everything is environment variables — no config file that can leak into a repo.
Copy [`.env.example`](.env.example) to `.env` for Docker Compose.

| Variable | Default | Meaning |
| --- | --- | --- |
| `NOTEVOICE_BIND` | `127.0.0.1:17493` | Gateway listen address |
| `NOTEVOICE_PORT` | `17493` | Port used by Compose port mapping |
| `NOTEVOICE_ENGINE_EXTRAS` | empty | **Build-time:** Python extras baked into the image (`whisper,kokoro,diarization`) |
| `NOTEVOICE_ENGINE_MEM` / `NOTEVOICE_GATEWAY_MEM` | `8g` / `1g` | **Compose:** memory ceilings (not reservations) |
| `NOTEVOICE_TLS_HOST` / `NOTEVOICE_TLS_PORT` | `notevoice.localhost` / `8443` | **Compose `tls` profile:** Caddy hostname and host port |
| `COMPOSE_PROFILES` | empty | **Compose:** start `llm`/`tls` without extra flags |
| `NOTEVOICE_DATA_DIR` | `~/.local/share/notevoice` / `%LOCALAPPDATA%\NoteVoice` | Database, audio, samples, models |
| `NOTEVOICE_UI_DIR` | `./ui` | Static console directory |
| `NOTEVOICE_ENGINE_URL` | `http://127.0.0.1:17494` | Engine base URL |
| `NOTEVOICE_ENGINE_TOKEN` | empty | Shared gateway↔engine token |
| `NOTEVOICE_ENGINE_HOST` / `_PORT` | `127.0.0.1` / `17494` | Engine bind |
| `NOTEVOICE_REQUIRE_AUTH` | `false` | Require an API key for every request |
| `NOTEVOICE_API_KEY` | empty | Bootstrap gateway key |
| `NOTEVOICE_API_KEYS` | empty | `name:secret:scope\|scope` list |
| `NOTEVOICE_CORS_ORIGINS` | empty | Extra allowed browser origins (whole-origin match) |
| `NOTEVOICE_MAX_UPLOAD_MB` | `512` | Upload ceiling (enforced before parsing, +1 MB slack) |
| `NOTEVOICE_REQUEST_TIMEOUT_SECS` | `600` | Per-request deadline (`504` when exceeded); `0` disables, SSE exempt |
| `NOTEVOICE_MAX_CONCURRENCY` | `2` | Engine: heavy inference jobs at once; extra callers get `503` |
| `NOTEVOICE_LOG_FORMAT` | text | `json` for one JSON object per line |
| `NOTEVOICE_RETENTION_DAYS` | `0` | Prune meetings/captures/audio older than N days; `0` keeps everything |
| `NOTEVOICE_ALLOW_MOCK` | `true` | Use demo engines when real ones are missing |
| `NOTEVOICE_TTS_ENGINE` | `kokoro` | Default TTS engine |
| `NOTEVOICE_STT_MODEL` | `whisper-base` | Default STT model |
| `NOTEVOICE_SUMMARY_PROVIDER` | `local` | `local`, `ollama`, `openai-compatible` |
| `NOTEVOICE_MODELS_DIR` | `<data>/models` | Model weights |
| `NOTEVOICE_OUTPUT_SAMPLE_RATE` | `24000` | TTS output rate |
| `NOTEVOICE_WHISPER_CPP` | `whisper-cli` | whisper.cpp binary |
| `NOTEVOICE_PIPER_BIN` / `_MODEL` | `piper` / first `.onnx` | Piper TTS |
| `NOTEVOICE_LUXTTS_BIN` | — | LuxTTS binary |
| `NOTEVOICE_NATIVE_LIB` | auto | Path to `libnotevoice_audio.so` / `notevoice_audio.dll` |
| `NOTEVOICE_CAPTURE_CMD` | empty | Loopback recorder printing s16le PCM on stdout |
| `NOTEVOICE_OLLAMA_URL` / `_MODEL` | `http://127.0.0.1:11434` / `qwen2.5:3b` | Local LLM |
| `NOTEVOICE_OPENAI_BASE_URL` / `_MODEL` / `_API_KEY` | — | Any local OpenAI-compatible server |
| `NOTEVOICE_ALLOW_MODEL_DOWNLOAD` | `1` | `0` forbids model downloads entirely (packs and preloaded models still work) |
| `NOTEVOICE_TELEMETRY` | `false` | Reserved; nothing is collected either way |

---

## Using the product

A five-minute tour of the console (all local):

1. **Meetings → Record.** Pick a language, press record. Speak, or share a tab
   with "share audio" to capture both sides. Captions appear live.
2. **Stop.** The take is transcribed, speaker-labelled and stored; the meeting
   switches to the Summary tab and generates a summary with action items.
3. **Transcript tab.** Edit or delete any line; timestamps stay accurate.
4. **Ask this meeting.** "What did we decide about the release date?" — the
   answer cites the lines it used.
5. **Export.** Markdown, plain text, SRT, VTT, JSON, HTML, PDF, DOCX.
6. **Voice studio.** Open Voices → *Create voice* → upload 3–10 seconds of
   reference audio → give it a name and a persona. Then Write → type text →
   choose engine, voice, effects → *Generate*. Watch the queue via SSE, play the
   result, create variants, favourite them.
7. **Stories.** Create a story, add clips on tracks, drag them on the timeline,
   press *Render* for one mixed WAV.
8. **Speak → Captures.** Review dictation history, re-transcribe with a
   different model, clean up, promote a capture to a meeting.
9. **Settings.** Engine availability with install hints, model inventory and
   disk usage, retention, CORS, API keys, audit log, storage stats.
10. **Command palette.** `Ctrl-K` / `⌘K` searches the whole archive.

Dictation from a terminal:

```bash
notevoice dictate --seconds 8            # record 8 s, transcribe, paste
notevoice dictate --seconds 8 --no-paste # print instead of pasting
mkfifo /tmp/nv-dictate
notevoice dictate --listen < /tmp/nv-dictate &
echo start > /tmp/nv-dictate; echo stop > /tmp/nv-dictate
```

See [docs/DICTATION.md](docs/DICTATION.md) for the hotkey recipe.

---

## Installing real models and engines

Install models from **Models** in the console, or from the CLI. Every file is
checked against a checksum pinned in the catalogue before it is used:

```bash
notevoice setup                 # machine check → recommended starter tier (light/balanced/best)
notevoice models list           # catalogue with size, licence, RAM needs and state
notevoice models pull kokoro-82m-int8
notevoice models export kokoro-82m-int8 whisper-cpp-base-en   # .nvpack for an offline machine
notevoice offline on            # block every download and cloud LLM call
```

The runtimes ship with `pip install 'notevoice-engine[local]'`, the Docker
image and the desktop installers: whisper.cpp, faster-whisper, Parakeet ONNX,
Kokoro ONNX and Piper. Local summaries use the managed llama.cpp runtime from
the catalogue, Ollama, or any OpenAI-compatible server. Downloads happen
only when someone asks for a model. `NOTEVOICE_ALLOW_MODEL_DOWNLOAD=0`
forbids them entirely, and offline mode blocks them at runtime. Full guide:
[docs/MODELS.md](docs/MODELS.md).

---

## CLI reference

```bash
notevoice doctor                       # gateway, engine, data dir, auth mode
notevoice info                         # system + storage stats
notevoice meetings [--query text]
notevoice transcript <meeting-id>
notevoice summarize <meeting-id> --template standup
notevoice export <meeting-id> --format pdf --out minutes.pdf
notevoice tts "Text to speak" --voice <id> --engine kokoro --out speech.wav
notevoice transcribe clip.wav --model whisper-base --refine
notevoice captures
notevoice search "release date"
notevoice chat <meeting-id> "What did we decide?"
notevoice keys
notevoice dictate --seconds 6 [--no-paste] [--command '…'] [--listen]
```

Global flags: `--server <url>` (env `NOTEVOICE_URL`, default
`http://127.0.0.1:17493`), `--token <key>` (env `NOTEVOICE_API_KEY`).

---

## API and MCP

Base URL `/api/v1`. Health is public: `GET /healthz` (503 when the database is
unusable) and `GET /healthz?deep=true` (also probes the engine).

```bash
# create a meeting, add a line, summarise, export
curl -X POST localhost:17493/api/v1/meetings -H 'content-type: application/json' \
  -d '{"title":"Board review","language":"en"}'

curl -X POST localhost:17493/api/v1/meetings/$ID/segments \
  -H 'content-type: application/json' \
  -d '{"start_ms":0,"end_ms":2000,"speaker":"Ada","text":"We ship on Friday."}'

curl -X POST localhost:17493/api/v1/meetings/$ID/summarize \
  -H 'content-type: application/json' -d '{"template":"standard"}'

curl -OJ "localhost:17493/api/v1/meetings/$ID/export?format=srt"

# transcribe audio, then speak text
curl -X POST localhost:17493/api/v1/transcribe -F audio=@clip.wav -F refine=true
curl -X POST localhost:17493/api/v1/tts -H 'content-type: application/json' \
  -d '{"text":"Hello from your own GPU.","voice_id":null,
       "effects":[{"kind":"radio","amount":0.5}]}'

# live progress (SSE)
curl -N localhost:17493/api/v1/events
```

Full reference — every route, field, error code and limit — is in
[docs/API.md](docs/API.md). Error responses are JSON; 5xx bodies carry an opaque
`reference` that matches the server log, never internals.

**MCP:** seven tools at `POST /mcp` (JSON-RPC 2.0, protocol `2024-11-05`).
Setup for Claude Code, Cursor, Cline and VS Code is in
[docs/MCP.md](docs/MCP.md).

---

## Testing and verification

```bash
make test      # C++ unit tests + cargo tests + pytest + console checks
make smoke     # boots both services on temp ports and drives the whole API
```

Measured on this checkout:

| Suite | Result | Covers |
| --- | --- | --- |
| C++ `native/build/test_audio` | **43/43 checks** | Resampler response/phase, ring buffer wraparound, VAD hysteresis, ducked mixer/limiter, WAV round-trips |
| Rust `cargo test --workspace` | **44 tests** | Store (incl. retention pruning, search limit clamping, schema versioning), stories, PCM mixing, PDF/DOCX structure, key hashing, queue recovery, CORS origins, and 10 HTTP integration tests driving the real router (request ids, metrics, readiness, auth scopes, body ceilings) |
| Python `pytest` | **84 tests** | Chunking edge cases (abbreviations, CJK, tags), DSP invariants, filler removal, summaries/actions, speaker clustering, streaming sessions, chat grounding, full HTTP surface, hardening (token compare, 413, upload limits) and the admission gate (503 + Retry-After, slot release, ungated live chunks) |
| `node scripts/check-ui.mjs` | **pass** | Console markup, every one of the 90 classes has a CSS rule, shell ids, view wiring, init path |
| `python3 scripts/check-docker.py` | **90 checks pass** | Dockerfile stages, every local `COPY` source and `--from` reference, the entrypoint executed against stub binaries for `all`/`engine`/`gateway`/passthrough, Compose structure (health gating, capabilities, log rotation, memory ceilings, loopback bind, declared volumes), the TLS Caddyfile, `.dockerignore` and `.env.example` coverage of every `${VAR}` Compose uses |
| `scripts/smoke.sh` | **102/102 checks** | Meetings, transcripts, eight export formats (PDF/DOCX magic bytes), voice cloning and multi-sample upload, TTS queue + audio, diarization, captures, live streaming, meeting chat, story rendering, model inventory/unload, capture helper, dictation daemon, MCP tools, keys, audit, CLI, a security block (invalid keys, read-only keys, lookalike origins, oversized settings, 20 parallel reads) and an operations block (request ids, metrics, readiness, schema version, backup round-trip, corrupted-backup rejection) |
| `cargo clippy --workspace --all-targets -- -D warnings` | **clean** | — |
| `cargo build --release` | **OK** | Gateway + CLI |
| Manual | **verified** | `SIGTERM` drains connections and exits 0; console loads under CSP and unlocks; a hung upstream returns `504` after exactly the configured budget; JSON logs parse line by line; every console view rendered in Chromium at 1440×960 against seeded data with no horizontal overflow and no console errors |

What was **not** verified here: microphone/system-audio capture (no audio device
in the build VM), Windows binaries executed on a real Windows host (cross-compile
only), an actual container run, and the two upstream trees compiled in place
(they are vendored as reference sources and are not part of any build target). There is no Docker daemon in this build VM,
so the image was never built or started here: the Docker delivery is covered by
`scripts/check-docker.py` (static checks plus a real execution of the entrypoint
against stub binaries) and by the `docker` CI job, which builds the image, boots
Compose and probes `/healthz`, the console, `/api/v1/metrics` and container-to-
container engine reachability, then repeats the boot in single-container mode.

---

## Production readiness

- **Lifecycle:** `SIGTERM`/`SIGINT` drain in-flight requests. `/healthz` and
  `/readyz` answer `503` when the database is unreadable **or while the process
  is draining**, so an orchestrator stops routing before exit. `?deep=true`
  adds the engine probe. Only two public endpoints exist, and neither leaks
  filesystem paths.
- **Observability:** `/api/v1/metrics` in Prometheus text format (requests,
  status classes, inflight, auth failures, request timeouts, storage gauges)
  behind the normal auth middleware. Every response carries `x-request-id`
  (sane incoming ids are echoed, hostile ones replaced) and
  `x-response-time-ms`; the id is also a field on the request log line.
- **Bounded requests:** `NOTEVOICE_REQUEST_TIMEOUT_SECS` (default 600) gives one
  deadline per request and returns `504` with the budget in the body; SSE
  progress streams are deliberately exempt. Verified against a socket that
  accepts and never answers: `504` at 1.004 s with a 1 s budget.
- **Backpressure:** the engine admits `NOTEVOICE_MAX_CONCURRENCY` heavy jobs (TTS,
  transcription, diarization, summaries, chat, downloads) and answers `503` +
  `Retry-After: 2` beyond that, instead of oversubscribing CPU/GPU threads.
  Live caption chunks bypass the gate so subtitles stay live during synthesis.
- **Recoverable state:** the database is stamped with `PRAGMA user_version`; a
  file from a newer release is refused with an actionable error rather than
  written to, and a damaged file fails `PRAGMA quick_check` at boot.
- **Backups:** `python3 scripts/backup.py --out …` takes an online, WAL-safe
  snapshot and writes a manifest (schema version, row counts, SHA-256);
  `--verify` proves checksum, integrity and version, and rejects tampered
  archives with a non-zero exit code.
- **Deployment hardening:** the Compose app containers drop all capabilities,
  set `no-new-privileges`, and cap PIDs; the runtime image is non-root with a
  Python healthcheck.
- **CI:** `.github/workflows/ci.yml` builds the C++ core and runs the C++, Rust
  (tests + clippy), Python, console and end-to-end suites on every push and PR.
- **Logging:** human-readable by default, `NOTEVOICE_LOG_FORMAT=json` for
  journald/Loki/CloudWatch. 5xx bodies expose only a `reference` that matches
  the log entry.

Known operational limits: the store is single-writer (SQLite WAL) and
single-tenant; `NOTEVOICE_RETENTION_DAYS` is the only automated data lifecycle;
metrics are process-local (they reset on restart, as Prometheus counters are
expected to).

---

## Security and privacy posture

- **No outbound network calls.** The gateway only dials the engine URL; the
  engine only dials your local LLM. There is no analytics, crash reporting,
  licence check or auto-update.
- **Loopback by default**, with an explicit warning path if you expose it
  without authentication.
- **Keys** are generated from the OS CSPRNG, stored as SHA-256 hashes, compared
  in constant time, and scoped `read`/`write`. The plaintext is returned once.
- **Brute-force limit:** 20 failed authentications per peer per minute → `429`.
- **Bounded inputs:** a single body ceiling (default 513 MB) is enforced before
  parsing in both gateway and engine; settings values are capped at 8 KB and
  100 keys per request.
- **Browser safety:** strict CSP (`script-src 'self'`, `frame-ancestors 'none'`),
  `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`,
  `X-Frame-Options: DENY`, permissions policy, and CORS that compares whole
  origins (lookalikes such as `http://localhost.evil.com` are rejected).
- **Opaque failures:** 5xx responses return `{"error":"internal error",
  "reference":"…"}`; the detail goes to the log only.
- **Audit trail:** every mutation, key change, settings update, model download
  and agent write is recorded.
- **Retention** is enforced at startup and every six hours.
- **Durability:** SQLite in WAL mode with a busy timeout; deleting a meeting
  cascades to its segments and summaries.

Threat model, hardening checklist and reporting guidance:
[docs/SECURITY.md](docs/SECURITY.md).

---

## Troubleshooting

| Symptom | Cause / fix |
| --- | --- |
| `engine unreachable` in `notevoice doctor` | The Python engine is not running. Start it: `cd engine && .venv/bin/python -m notevoice_engine`. Check `NOTEVOICE_ENGINE_URL` and that `NOTEVOICE_ENGINE_TOKEN` matches on both sides. |
| `401 missing API key` from curl | Auth is on. Send `Authorization: Bearer <key>`; see [Keys and authentication](#keys-and-authentication--everything-you-need). |
| Console shows "This gateway needs an API key" | Paste the key you set in `NOTEVOICE_API_KEY`, or create one (Settings is reachable only after unlocking; use the bootstrap key). To clear a wrong key: Settings → Session API key → Forget key, or clear `notevoice_token` in browser storage. |
| `403 key lacks the 'write' scope` | The key is read-only. Create a key with `write` or `*`. |
| `429` on API calls | 20 failed auth attempts in a minute from that peer. Wait a minute, or fix the key. |
| Microphone does nothing in the browser | Browsers require a secure context: use `http://127.0.0.1` / `http://localhost`, or HTTPS. Remote-LAN HTTP will not prompt. |
| No system audio in a recording | Use "share tab/screen **with audio**". On Linux, `parec`/`pw-record`/`arecord` enable native loopback; Windows needs `NOTEVOICE_CAPTURE_CMD`. See [docs/CAPTURE.md](docs/CAPTURE.md). |
| TTS returns speech-shaped noise | The demo engine is active. Install Kokoro (`pip install 'notevoice-engine[kokoro]'`) or Piper, then check Settings → Local engines. |
| Summaries are plain extracts | `NOTEVOICE_SUMMARY_PROVIDER=local` is deterministic and offline. Run Ollama and set `ollama`, or point at a local OpenAI-compatible server. |
| `database is locked` | Should not happen: WAL + 5 s busy timeout. If it does, check that only one gateway process uses the data directory. |
| Port already in use | Another instance is running. `ss -ltnp \| grep 17493`, or set `NOTEVOICE_BIND=127.0.0.1:17593`. |
| Upload rejected with `413` | File exceeds `NOTEVOICE_MAX_UPLOAD_MB` (default 512). Raise it and restart. |
| `make smoke` fails on a busy machine | It uses ports 17593/17594; free them, or run when the machine is idle. |
| Windows: `link.exe not found` | Install Visual Studio Build Tools with the C++ workload; rustup must use the MSVC toolchain. |
| Docker: engine unreachable | `docker compose logs engine`; confirm `NOTEVOICE_ENGINE_TOKEN` is set in `.env` (Compose refuses to start without it). |
| `503 engine is busy` | `NOTEVOICE_MAX_CONCURRENCY` heavy jobs are already running. Wait for `Retry-After`, or raise the limit to what the host can actually run. |
| `504 request timed out` | A job exceeded `NOTEVOICE_REQUEST_TIMEOUT_SECS` (600 s default). Raise it for long local model runs; `0` disables the deadline. |
| Startup: `database schema v… is newer` | The data directory was written by a newer NoteVoice build. Upgrade the binary instead of downgrading; restore a backup if you must roll back. |
| `/api/v1/metrics` returns 401 | Metrics are authenticated like the rest of the API — give Prometheus a `read` key. |

---

## Status and honest limitations

Verified in this build environment (Linux x86-64):

- All test suites pass: Rust (workspace + desktop), Python engine, console
  checks, the end-to-end smoke test and the Docker checks.
- Real models round-tripped: Kokoro and Piper speech, then whisper.cpp,
  faster-whisper and Parakeet transcription.
- The Docker image was built behind a TLS-inspecting proxy and run three
  ways: all-in-one, the organisation stack and the endpoint stack. The org
  stack was exercised over HTTPS with per-user keys: isolation, throttling,
  TTS/STT, backup and restore.
- The Linux desktop app was run on a virtual display.
- The Windows installer was cross-compiled (`NoteVoice_0.3.0_x64-setup.exe`)
  and its contents inspected.

Not verified here, and why:

- **Windows and macOS were not executed.** The sandbox does not run
  downloaded Windows binaries, and there is no Mac. The release workflow
  (`.github/workflows/desktop.yml`) builds on real Windows and macOS runners,
  and on Windows it starts the bundled engine and checks `/health` before
  packaging. Install the `.exe` on a test machine before rolling out.
- **The managed llama.cpp server was not executed.** Local-LLM summaries were
  tested against a protocol-compatible stub. Ollama and OpenAI-compatible
  servers work the same way.
- **Unsigned installers.** SmartScreen and Gatekeeper warn until you add a
  code-signing certificate (see [docs/DESKTOP.md](docs/DESKTOP.md#signing)).
- **macOS meeting prompts.** macOS has no unprivileged microphone-usage query,
  so the app lists running meeting apps but cannot prompt automatically.
- **Auto-join is not implemented.** It needs desktop automation of
  third-party meeting apps.
- **PyTorch engines** (Qwen3-TTS, Chatterbox, OmniVoice, TADA) are adapters.
  Install their packages per [docs/MODELS.md](docs/MODELS.md); the default
  image and installers ship the ONNX/CTranslate2 runtimes only.

Full parity matrix against both upstream projects:
[docs/FEATURES.md](docs/FEATURES.md).

---

## Packaging and distribution (zip)

`dist/notevoice-ai-0.3.0.zip` contains the complete source: `native/`,
`crates/`, `engine/`, `ui/`, `desktop/`, `deploy/`, `docker/`, `scripts/`,
`docs/`, the CI workflows and both upstream trees in `upstream/`. Build
output, virtualenvs, the frozen engines and secrets are left out, because
they are reproducible or must never ship.

The Windows installer is delivered separately as
`NoteVoice_0.3.0_x64-setup.exe`. To rebuild it on Linux:

```bash
make windows      # embedded engine + cross-compiled app + NSIS installer
```

Verify before distributing:

```bash
sha256sum dist/notevoice-ai-0.3.0.zip NoteVoice_0.3.0_x64-setup.exe
```

---

## License and attribution

MIT — see [LICENSE](LICENSE).

NoteVoice.ai is an independent re-implementation that unifies the feature sets
of [Voicebox](https://github.com/jamiepine/voicebox) (MIT, © Jamie Pine) and
[Meetily](https://github.com/Zackriya-Solutions/meetily) (MIT, © Zackriya
Solutions). Their concepts, workflows and API shapes inspired this product; no
upstream source files are copied verbatim. Per-feature attribution and parity
notes are in [docs/FEATURES.md](docs/FEATURES.md).
