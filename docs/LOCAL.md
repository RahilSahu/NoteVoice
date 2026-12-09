# Running NoteVoice locally (no Docker, no cloud)

The one-command local run: both halves of the product — the Meetily-style
meeting side (recording, transcription, diarization, summaries, exports,
chat with meetings) and the Voicebox-style voice side (TTS, voice profiles
and cloning, stories, dictation) — running as two processes on your own
machine. Nothing is uploaded anywhere, no account is needed, and no model
is downloaded unless you explicitly ask for one.

```bash
scripts/run-local.sh          # or: make local
scripts/run-local.sh --demo   # or: make local-demo  (demo engines, see below)
scripts/run-local.sh --check  # toolchain check only, starts nothing
```

Then open <http://127.0.0.1:17493>.

For Docker, systemd and team deployments see [DEPLOYMENT.md](DEPLOYMENT.md).
For what each feature does see [FEATURES.md](FEATURES.md); for the API see
[API.md](API.md).

## Prerequisites

| Component | Version | Why | Install hint |
| --- | --- | --- | --- |
| Rust / cargo | >= 1.88 (`rust-version` in `Cargo.toml`) | builds the gateway | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh`, then restart the shell |
| Python | >= 3.10, with `venv` | runs the inference engine | Debian/Ubuntu: `sudo apt install python3 python3-venv`; macOS: `brew install python@3.12` |
| OS | Linux or macOS | Windows: see [WINDOWS.md](WINDOWS.md) | — |

That is all. The C++ audio core (`native/`) is **not** needed for the local
run — the engine works without it and reports it as unavailable in
`/health`; build it later with `make native` if you want the native
capture/mixing path ([CAPTURE.md](CAPTURE.md)). `curl` is handy for probing
but not required; the script polls health with Python.

Not sure your machine is ready? Run the check first — it starts nothing
and creates nothing:

```bash
scripts/run-local.sh --check
```

## The one-command run

```bash
scripts/run-local.sh
```

The script:

1. Checks for `cargo` and `python3` and prints exact install hints if
   either is missing.
2. Creates `engine/.venv` if absent and installs the engine into it in
   editable, minimal mode — base dependencies from `engine/pyproject.toml`
   only (FastAPI, uvicorn, numpy). Heavy model backends are opt-in extras
   and are never installed automatically (see "Adding real local models").
3. Builds the Rust gateway in **debug** mode. Debug is chosen on purpose:
   the first build is much faster, and the gateway is a thin API/console
   layer — all inference happens in the engine process. For a release
   build use `make build` and see [DEPLOYMENT.md](DEPLOYMENT.md).
4. Generates a shared gateway↔engine token once (see "Security posture")
   and starts:
   - engine: `http://127.0.0.1:17494` (`/health`)
   - gateway: `http://127.0.0.1:17493` (`/healthz`, console at `/`)
5. Waits for the gateway `/healthz` to answer `200`, then prints the URL.

Both meeting features and voice features are live from that one command —
they share the same gateway, database and engine.

## Stopping

Press **Ctrl-C** in the terminal running the script. It traps SIGINT and
stops both the gateway and the engine; your data is kept for the next run.
Closing the terminal (SIGTERM) does the same. There is nothing to
`docker down` and no background daemon is left behind.

## Demo mode (no weights)

```bash
scripts/run-local.sh --demo
```

Demo mode is for trying the whole product, running the test surface, or
working air-gapped:

- Installs **only** the minimal engine dependencies — heavy extras are
  skipped even if `NOTEVOICE_ENGINE_EXTRAS` is set — and downloads
  **no model weights, ever**. Model downloads elsewhere in the product are
  opt-in too; demo mode simply makes "nothing to download" the guarantee.
- Sets `NOTEVOICE_ALLOW_MOCK=true` and pins TTS to the deterministic demo
  engine, so STT/TTS fall back to the built-in demo engines instead of
  looking for Whisper/Kokoro/Piper.
- Summaries use the deterministic local extractor
  (`NOTEVOICE_SUMMARY_PROVIDER=local`), no LLM.

**What works for real in demo mode:** meetings and segments, full-text
search, summaries and action items (extractive), exports
(Markdown/PDF/DOCX/SRT/VTT/HTML/JSON), voice profiles and samples, the
generation queue with versions/effects, stories and timeline rendering,
meeting chat (extractive, with citations), MCP tools, API keys and the
audit log — the full product surface, as exercised by `scripts/smoke.sh`.

**What is placeholder:** the demo engines' output itself. Demo TTS is
speech-shaped audio, not intelligible speech, and demo STT returns
placeholder transcripts rather than recognising your words. Speaker
labels, timing, queueing and file formats around them are real; the
recognition/synthesis quality is exactly what the real models below add.

## Adding real local models

Everything stays on this machine — these are local binaries and weights,
not cloud services. Models live in `./.notevoice-data/models` in the local
run (`NOTEVOICE_MODELS_DIR`).

### Speech to text (meetings, dictation)

Pick one backend ([FEATURES.md](FEATURES.md) lists both as adapters in
`engine/notevoice_engine/providers/stt.py`):

- **whisper.cpp** — install the binary (`brew install whisper-cpp`, or
  build from the whisper.cpp project), put the `ggml-*.bin` model in the
  models directory, and point the engine at the binary if it is not on
  `PATH` as `whisper-cli`:

  ```bash
  NOTEVOICE_WHISPER_CPP=/usr/local/bin/whisper-cli scripts/run-local.sh
  ```

- **faster-whisper** — the Python backend, installed as an engine extra
  into the same venv the script manages:

  ```bash
  engine/.venv/bin/pip install -e 'engine[whisper]'
  scripts/run-local.sh
  ```

  Or have a first (non-demo) run install it for you:
  `NOTEVOICE_ENGINE_EXTRAS=whisper scripts/run-local.sh`.
  Select the model with `NOTEVOICE_STT_MODEL` (default `whisper-base`).

### Text to speech (voices, stories)

- **Kokoro** — Python extra, 50+ voice ids at runtime:

  ```bash
  engine/.venv/bin/pip install -e 'engine[kokoro]'
  scripts/run-local.sh        # NOTEVOICE_TTS_ENGINE defaults to kokoro
  ```

- **Piper** — a separate local binary plus a voice: install `piper`, put
  the voice `.onnx` (and its `.json`) in the models directory, then:

  ```bash
  NOTEVOICE_PIPER_BIN=piper NOTEVOICE_PIPER_MODEL=/path/to/voice.onnx scripts/run-local.sh
  ```

Other TTS engines, diarization (`engine[diarization]`), dictation setup
and system-audio capture are covered in [FEATURES.md](FEATURES.md),
[DICTATION.md](DICTATION.md) and [CAPTURE.md](CAPTURE.md). Check what the
engine can actually see at any time with `make doctor` or
**Settings → Local engines** in the console.

## Local LLM summaries (Ollama)

Summaries and dictation refinement work without any LLM (deterministic
local extractor). To use a local LLM instead, run [Ollama](https://ollama.com)
on the same machine — still no cloud:

```bash
ollama pull qwen2.5:3b
NOTEVOICE_SUMMARY_PROVIDER=ollama scripts/run-local.sh
```

Defaults are `NOTEVOICE_OLLAMA_URL=http://127.0.0.1:11434` and
`NOTEVOICE_OLLAMA_MODEL=qwen2.5:3b`. Any local OpenAI-compatible server
(vLLM, llama.cpp server) works too via `NOTEVOICE_OPENAI_BASE_URL`,
`NOTEVOICE_OPENAI_MODEL` and `NOTEVOICE_OPENAI_API_KEY` — see
`.env.local.example`. Provider details: [DEPLOYMENT.md](DEPLOYMENT.md).

## Data location

Everything the local run writes lives in one place:

```text
./.notevoice-data/
  notevoice.db     meetings, transcripts, voices, generations, keys, audit
  audio/  recordings/  voices/    stored audio and reference samples
  models/          downloaded/installed model weights (NOTEVOICE_MODELS_DIR)
  logs/            engine.log and gateway.log for the latest run
  engine-token     the shared local secret (mode 600, never printed)
```

Override with `NOTEVOICE_DATA_DIR=/some/other/dir scripts/run-local.sh`.
Back it up with `python3 scripts/backup.py --data ./.notevoice-data --out backup.tar.gz`
(see [DEPLOYMENT.md](DEPLOYMENT.md)).

> Do not commit `.notevoice-data/` — it contains your recordings,
> transcripts and the engine token. (The repo `.gitignore` already covers
> `.env.local`; add `.notevoice-data/` to it before committing a checkout
> you have run locally.)

## Security posture (loopback only)

- Both processes bind to `127.0.0.1` only, and the script **refuses to
  start** if `NOTEVOICE_BIND` or `NOTEVOICE_ENGINE_HOST` is set to a
  non-loopback address.
- Because of that, the gateway runs with `NOTEVOICE_REQUIRE_AUTH=false`:
  no API key is needed from your own browser on your own machine. Anyone
  who can already run code as your user could read the data directory
  anyway — the token and database are files, not a network boundary.
- The engine is not meant to be reached directly: the gateway and engine
  share a random token, generated on first run into
  `./.notevoice-data/engine-token` (mode `600`). The script never prints
  it in full (or at all).
- Nothing calls out to the network at runtime: no telemetry
  (`NOTEVOICE_TELEMETRY` is reserved and collects nothing), and model
  downloads happen only when you explicitly request one in the console.
- To share an instance with a team, do **not** widen these binds. Use the
  Docker/systemd deployment with `NOTEVOICE_REQUIRE_AUTH=true` and scoped
  keys instead: [DEPLOYMENT.md](DEPLOYMENT.md), [SECURITY.md](SECURITY.md).

## Environment reference

`.env.local.example` (repo root) mirrors every variable the script uses,
with the same loopback defaults: binds, ports, data/models directories,
token handling, engine selection, summary provider and limits. The script
sets them itself, so copying the file is only needed when you want to
override something persistently or run the two processes by hand:

```bash
cp .env.local.example .env.local   # edit, then:
set -a; source .env.local; set +a
scripts/run-local.sh
```

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `FAIL cargo not found` | Install Rust >= 1.88 via rustup (hint is printed by `--check`); distro `cargo` packages are often older than 1.88 |
| `FAIL python3 venv module unavailable` | `sudo apt install python3-venv` (Debian/Ubuntu); the venv is created at `engine/.venv` |
| `port 17493/17494 already in use` | A previous run (or another NoteVoice) is still up — Ctrl-C that terminal first; check with `curl http://127.0.0.1:17493/healthz` |
| Engine or gateway "exited during startup" | The script tails the failing log for you; full logs are in `./.notevoice-data/logs/` |
| Transcripts/TTS sound like placeholders | You are on the demo engines — install a real backend (above) and run without `--demo`; confirm in **Settings → Local engines** |
| First run is slow | One-time costs only: pip install into `engine/.venv` and the debug Rust build; later runs reuse both |
| Microphone does nothing | Open the console as `http://127.0.0.1:17493` exactly — browsers treat `127.0.0.1` as a secure context; other hostnames may block capture. See [CAPTURE.md](CAPTURE.md) |
| Changed a variable, nothing changed | Exported environment wins over `.env.local` in your shell; check `env \| grep NOTEVOICE` |
| Want a clean slate | Stop the run, move `./.notevoice-data` aside (it holds everything), start again — a fresh token and database are created |
