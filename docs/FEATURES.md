# Feature parity

Honest status of every feature in the two upstream projects this product
unifies. Status legend:

- **Yes** — implemented and covered by a test or an end-to-end run.
- **Adapter** — implemented, but the real capability needs an operator-installed
  model, binary or platform hook.
- **No** — not implemented in this repository (documented, with the gap named).

## Voicebox (voice I/O studio)

| Upstream feature | NoteVoice.ai | Where |
| --- | --- | --- |
| Multi-engine TTS (Voicebox 0.7 set) | **Yes** for Kokoro (in-process ONNX, 54 voices) and Piper (190 voices, 58 languages), verified with real models; **Adapter** for the PyTorch engines — Chatterbox (+Turbo), Qwen3-TTS, Qwen CustomVoice, Qwen VoiceDesign, TADA, LuxTTS, OmniVoice (CC-BY-NC, flagged) | `providers/tts.py` |
| Voice cloning from a reference sample | **Adapter** — reference audio stored per profile and passed to the engine | `routes/voices.rs`, `tts.py` |
| Multi-sample cloning | **Yes** — any number of reference clips per profile, merged into one conditioning clip at synthesis time | `routes/voices.rs`, `audio.py::concat_wav_files` |
| 50+ curated preset voices | **Yes** — 54 Kokoro voices seeded (additive, existing installs keep their ids) | `Db::seed_presets`, `GET /voices/presets` |
| 23 languages | **Adapter** — engine-declared language lists; UI language selector | `tts.py` |
| Post-processing effects | **Yes** — 10 effect kinds, 7 presets, deterministic DSP | `engine/notevoice_engine/effects.py` |
| Paralinguistic tags (`[laugh]`, `[sigh]`) | **Adapter** — passed to engines that support them; `strip_tags` for those that do not | `refine.py` |
| Unlimited length (chunk + crossfade) | **Yes** — sentence-aware chunker, abbrev/CJK/tag aware, equal-power crossfade | `chunking.py`, `audio.py` |
| Generation versions (original, effects, takes, source, favourites) | **Yes** — `version_of`, `take`, `effects`, `favorite`, per-version provenance | `routes/audio.rs` |
| Async generation queue + SSE + retry + stale recovery | **Yes** — serial worker, SSE `/events`, retry endpoint, restart recovery | `queue.rs`, `db.rs` |
| Voice profiles (create, import, export, persona, default effects) | **Yes** — portable JSON with embedded sample and sample list | `routes/voices.rs` |
| Stories / multi-track timeline editor | **Yes** — story rows, clips with track + offset, click-to-edit timeline, render to one mixed WAV | `routes/stories.rs`, `stories.rs`, `audio.rs`, `ui/app.js` |
| Global dictation hotkey + accessibility auto-paste | **Yes** — `notevoice dictate` daemon (`start`/`stop` over stdin/FIFO) with wtype/xdotool/osascript/clipboard paste backends | `crates/notevoice-cli/src/main.rs` |
| In-app microphone on text fields | **Yes** — browser capture feeds transcription and live captions | `ui/app.js` |
| Live partial transcripts (streaming ASR) | **Yes** — WebSocket `/stt/stream` plus HTTP `/stt/chunk`, rolling window, monotonic segments, persisted live | `streaming.py`, `routes/stream.rs` |
| LLM refinement of dictation | **Yes** — deterministic filler/stutter/correction cleanup, optional local LLM | `refine.py`, `providers/llm.py` |
| On-screen recording/transcribing pill | **Yes** — live status and partial text in the Record view | `ui/app.js` |
| Whisper STT (base→large, turbo) | **Yes** — whisper.cpp in-process (pywhispercpp) and faster-whisper with word timestamps; models from the hub; verified round trip | `providers/stt.py` |
| Parakeet STT (ONNX, 25 languages) | **Yes** — Parakeet TDT 0.6B v3 int8 via onnx-asr with VAD windows; verified | `providers/stt.py::ParakeetSTT` |
| Captures: replay, re-transcribe, refine, edit, promote, speak | **Yes** — all but audio replay in the console | `routes/audio.rs`, `ui/app.js` |
| Persona Compose / Speak-in-character | **Yes** — `/llm/compose`, `persona: true` on synthesis | `app.py`, `routes/audio.rs` |
| MCP server (HTTP + tools) | **Yes** — 13 tools, JSON-RPC 2.0, per-user scoped; agent speech reads Markdown as words | `routes/mcp.rs`, `speakable.rs` |
| REST API + OpenAPI docs | **Yes** (API); engine docs disabled deliberately | `docs/API.md` |
| OpenAI-compatible API (Voicebox 0.7) | **Yes** — `/v1/audio/speech` (wav, mp3, opus, aac, flac, pcm), `/v1/audio/transcriptions`, `/v1/audio/translations` (json, text, srt, vtt, verbose_json), `GET /v1/audio/voices`, `GET /v1/models`; OpenAI voice names aliased; any installed engine's built-in voice can be named | `routes/openai.rs` |
| Dubbing (Voicebox unreleased → 0.8) | **Yes** — analyse → translate (LLM or pasted SRT/VTT) → voice (preset or consented clone) → fit timing (≤1.35× atempo) → duck + mix → MP4 (dub + original tracks) / WAV / MP3 / SRT / VTT / TXT; verified end to end | `dub.py`, `routes/dub.rs`, Dubbing page |
| MP3 / M4B audiobook export | **Yes** — MP3, M4A, M4B with chapters, FLAC, Opus, AAC, PCM via ffmpeg (bundled in Docker and the Windows installer) | `transcode.rs`, `routes/stories.rs` |
| Voice design starting points | **Yes** — 13 curated starting points and description analysis | `voice_design.py` |
| First-run setup + engine readiness | **Yes** — machine check, starter tiers, readiness per capability with the fix to apply | `hub/system.py`, `readiness.py`, setup wizard |
| Voice design from a text description (Voicebox 0.7) | **Adapter** — Qwen VoiceDesign adapter, description passed as the voice instruction | `providers/tts.py::QwenVoiceDesignTTS` |
| One-command local run (no Docker) | **Yes** — `make local` / `make local-demo`, loopback only, demo mode needs no model downloads | `scripts/run-local.sh`, `docs/LOCAL.md` |
| Model management (download, unload, custom dir, disk accounting) | **Yes, beyond upstream** — 231-entry hub pinned to revisions + checksums, resumable verified downloads, mirrors, offline mode, `.nvpack` packs, folder scan, licence/commercial flags, shared-file-aware delete | `hub/`, Models page, `notevoice models` |
| GPU support (MLX/CUDA/ROCm/DirectML/XPU) | **Adapter** — CUDA for faster-whisper (`gpu` extra + compose override), Vulkan llama.cpp runtimes; PyTorch engines use their own device selection | `stt.py`, `hub/catalog.py` |
| Tauri desktop app | **Yes** — Tauri 2: tray, global dictation hotkey with paste + clipboard restore, notifications, autostart, single instance, embedded gateway, engine child that exits with the app; Linux run verified, Windows installer cross-built, macOS via CI | `desktop/src-tauri` |

## Meetily (meeting assistant)

| Upstream feature | NoteVoice.ai | Where |
| --- | --- | --- |
| Local-first, no data leaves the machine | **Yes** — no outbound calls unless an operator requests a model download; loopback bind by default | `config.rs`, `app.py` |
| Real-time transcription | **Yes** — 2 s chunks from the recorder produce partials and persisted live segments | `routes/stream.rs`, `ui/app.js` |
| Local Whisper / Parakeet models | **Yes** — whisper.cpp, faster-whisper and Parakeet installed from the hub and verified | `providers/stt.py` |
| AI summaries with provider choice | **Yes** — managed local llama.cpp (catalogue GGUF models), Ollama, OpenAI-compatible, Anthropic, OpenAI, Groq, OpenRouter (cloud refused offline); keys masked | `providers/llm.py`, `llm_settings.rs` |
| Summary editor / custom templates | **Yes** — six templates plus user templates, editable Markdown result | `summarize.py`, Settings |
| Import & enhance (re-transcribe imported audio) | **Yes** — upload path and `retranscribe` with a different model | `routes/meetings.rs`, `routes/audio.rs` |
| Professional audio mixing (mic + system, ducking, clipping prevention) | **Yes** — C++ ducked mixer + OS loopback capture shim (`parec`/`pw-record`/`arecord`, avfoundation, WASAPI helper hook) | `native/src/mixer.cpp`, `native/src/capture.cpp` |
| Device selection UI | **Yes** — microphone picker in the console (remembered); system-audio backend auto-detected | `ui/app.js`, `native/src/capture.cpp` |
| Recording crash recovery | **Yes** — chunks persisted to IndexedDB while recording; recovery banner after a crash or reload; verified with a fake mic | `ui/app.js` |
| Meeting detection | **Yes** — Zoom, Teams, Webex, Slack, Discord, GoTo, Chime, FaceTime…; microphone-in-use on Linux (PulseAudio/PipeWire) and Windows; process list only on macOS | `presence.rs`, desktop notifications |
| Speaker identification | **Yes** — heuristic acoustic clustering, on-device; rename speakers across a meeting | `diarize.py`, `routes/meetings.rs` |
| Transcript translation | **Yes** — local or configured LLM, numbered batches | `providers/llm.py` |
| Action items across meetings | **Yes** — tracker with open/done/dropped, MCP tool | `routes/workspace.rs`, Actions page |
| Exports (Markdown/PDF/DOCX) | **Yes** — plus text, SRT, VTT, JSON and self-contained HTML; PDF and DOCX are generated natively with no dependencies | `export.rs`, `pdf.rs`, `docx.rs` |
| Auto-detect meetings | **Yes** — see meeting detection above | `presence.rs` |
| Auto-join meetings | **No** — needs automation of third-party meeting clients | — |
| Calendar integration | **Yes (offline)** — `.ics` import (file or paste) with RRULE/EXDATE/RECURRENCE-ID, upcoming card, start a meeting from an event; no cloud calendar access | `calendar.rs`, `routes/workspace.rs` |
| Chat with meetings | **Yes** — grounded Q&A with citations; optional local LLM, extractive by default | `chat.py`, `routes/insights.rs`, console chat panel |
| MCP / CLI / webhook integrations | **Yes** — MCP server + CLI (meetings, chat, stories data, dictate); webhook fan-out with HMAC-SHA256 signing on generation.completed, generation.failed, meeting.summarized (`NOTEVOICE_WEBHOOK_URLS`, `NOTEVOICE_WEBHOOK_SECRET`) | `routes/mcp.rs`, `crates/notevoice-cli`, `notevoice-core/src/webhooks.rs` |
| Self-hosted team deployment | **Yes, beyond upstream** — organisation server: Caddy TLS, per-user keys with data isolation, nightly backups + restore, GPU option, corporate proxy/CA, read-only containers; endpoints by Windows policy or Docker | `deploy/org`, `deploy/endpoint` |
| GDPR-oriented audit trail | **Yes** — audit log, retention, key hashing, per-user isolation, PII redaction for exports; compliance paperwork is yours | `db.rs`, `redact.rs`, `docs/SECURITY.md` |
| GPU acceleration (Metal/Vulkan/CUDA) | **Adapter** — depends on the installed STT backend | `providers/stt.py` |

## Product additions (not in either upstream)

- Per-user data isolation on shared servers with IDOR-safe routes (404 for
  other users' ids), personal cloned voices and scoped MCP, search and events
- PII and secret redaction (emails, phones, cards with Luhn check, IBAN,
  Aadhaar with Verhoeff check, API keys, JWTs, private keys) for exports, the
  API and MCP
- DNS-rebinding and cross-site protection for keyless loopback use; scoped
  keys with an admin tier; trusted-proxy client IPs; masked secrets
- Checksum-pinned model supply chain with mirrors, packs and image preloading
  for air-gapped sites
- Windows installer reproducibly cross-built from Linux (official CPython
  embeddable build + wheels; no packed executable)
- Full-text search, SSE progress, audit log, portable voice profiles,
  deterministic demo engines, live captions persisted as they are recognised

## Remaining gaps

1. Auto-join for Zoom, Teams or Meet: it needs desktop automation of
   third-party clients. (Pro or "coming soon" upstream too.)
2. macOS automatic meeting prompts: there is no unprivileged
   microphone-usage API, so running meeting apps are listed but no prompt
   appears.
3. Code-signed installers: the pipeline supports signing, but certificates
   are the publisher's.
4. PyTorch TTS engines are adapters. Their packages are installed per site
   (GPU-specific) and are not bundled.
