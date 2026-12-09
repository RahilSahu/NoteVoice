# Changelog

## 0.3.0 — 2026-12-09

### Deploy anywhere
- **Desktop app (Tauri 2)** for Windows, macOS and Linux. It embeds the
  gateway in-process and runs the engine as a private child that exits with
  the app (even on a crash). Also: tray menu, global `Ctrl+Shift+Space`
  dictation that pastes into any app and restores the clipboard, meeting-app
  notifications, start at login, single instance.
- **Windows installer cross-built from Linux** (`make windows`): official
  CPython 3.12 embeddable build and `win_amd64` wheels (checksum-pinned), with
  ffmpeg bundled. Release CI smoke-tests the embedded engine on a real Windows
  runner.
- **Organisation server** (`deploy/org`): Caddy HTTPS (internal CA, ACME or
  your certificate) in front of the gateway and engine, plus a backup
  container.
  - `install.sh` generates secrets and creates the admin key.
  - `notevoice keys create|revoke` manage users.
  - Hardening: read-only root filesystem, all capabilities dropped,
    key-scrubbed access logs.
  - Nightly backups with integrity check and restore; optional GPU override
    and Ollama.
- **Endpoints** (`deploy/endpoint`): organisation mode in the desktop app,
  configured by environment, Windows policy (GPO/Intune) or `server.json`.
  `Install-NoteVoiceEndpoint.ps1` does silent fleet installs. Docker
  workstation stacks: loopback-only on Linux, keyed on Docker Desktop.
- **Docker image:**
  - Base images are build arguments, for internal registries and mirrors.
  - Corporate proxy and CA support (build secret plus runtime
    `NOTEVOICE_EXTRA_CA_FILE`).
  - `NOTEVOICE_PRELOAD` bakes verified models into the image.
  - `gpu` extra for CUDA 12 / cuDNN 9.
  - `tini`; the engine restarts after a crash.
  - Placeholder output is off by default.

### Models and offline
- **Model hub:** 231 catalogue entries pinned to upstream revisions and
  checksums, including 190 Piper voices in 58 languages.
  - Resumable, verified downloads; mirror support (`NOTEVOICE_HF_ENDPOINT`).
  - Model packs (`.nvpack`) for air-gapped machines; folder scan.
  - Disk accounting; deletion keeps files other models still use.
  - Managed llama.cpp server with an idle reaper.
  - Starter tiers and a first-run setup wizard; readiness per capability.
- **Offline mode** switch (console, tray, CLI, environment): blocks downloads
  and cloud LLMs.
- Real runtimes run in-process: whisper.cpp (pywhispercpp), faster-whisper
  (word timestamps), Parakeet (onnx-asr), Kokoro (kokoro-onnx, 54 voices),
  Piper.

### Voicebox parity
- Dubbing: analyse → translate (LLM or pasted SRT/VTT) → voice (preset or
  consented clone) → fit timing → mix with ducking → export MP4, WAV, MP3,
  SRT, VTT or TXT.
- Exports: MP3, M4A, M4B with chapters, FLAC, Opus, AAC and PCM; SRT, VTT and
  TXT transcripts.
- Voice-design starting points (13); Qwen VoiceDesign receives the
  description.
- OpenAI-compatible additions:
  - `/v1/audio/transcriptions`, `/v1/audio/translations` and
    `GET /v1/audio/voices`.
  - Any installed engine's built-in voices can be named (for example Piper
    `en_US-lessac-medium`).
- Agent speech (MCP and `/v1/audio/speech`) reads Markdown as plain words.

### Meetily parity
- Meeting-app presence detection (mic usage on Linux and Windows); offline
  `.ics` calendar with recurrence; start a meeting from an event.
- Crash-safe recording (IndexedDB) with recovery; microphone picker.
- Cross-meeting action tracker; speaker rename; transcript translation.
- Bring-your-own LLM: local llama.cpp, Ollama, OpenAI-compatible, Anthropic,
  OpenAI, Groq, OpenRouter (cloud refused in offline mode). Custom summary
  templates.

### Security
- **Per-user isolation** (`NOTEVOICE_ISOLATE_USERS`):
  - Every row carries an owner, and every per-item route is guarded.
  - Another user's item answers 404, so ids cannot be probed.
  - Cloned voices are personal; presets are read-only for non-admins.
  - Lists, search, events, MCP and dubbing are all scoped.
- **Fixed in this release:**
  - Write keys could mint `*` keys (privilege escalation).
  - The legacy model download accepted arbitrary URLs.
  - Story clips and voice samples could be edited or deleted through another
    story's or voice's URL (IDOR).
  - Keyless loopback trust was reachable by DNS rebinding and cross-site
    form posts. `Host`/`Origin` are now checked on the gateway and the
    token-less engine.
- `admin` scope for keys, audit, settings, models and offline mode. Secret
  settings are masked in responses.
- Trusted-proxy client IPs (`NOTEVOICE_TRUSTED_PROXIES`, right-most
  untrusted hop) so one user's failed logins can't throttle everyone behind
  the proxy.
- PII and secret redaction (emails, phones, cards with Luhn check, IBAN,
  Aadhaar with Verhoeff check, API keys, JWTs, private keys) in exports, the
  API and MCP.

### Upgrade notes
See [docs/UPGRADE-0.3.0.md](docs/UPGRADE-0.3.0.md). The database migrates
automatically to schema v3.

## 0.2.0

- Voicebox 0.7 engines (Qwen CustomVoice, VoiceDesign, OmniVoice); OpenAI
  `/v1/audio/speech` and `/v1/models`; HMAC-signed webhooks; 54 Kokoro presets;
  `make local`. See [docs/UPGRADE-0.2.0.md](docs/UPGRADE-0.2.0.md).

## 0.1.0

- First release: meetings (capture, local transcription, diarization,
  summaries, exports, chat), voice studio (six engines, cloning, effects,
  stories), dictation CLI, MCP server, Docker delivery.
