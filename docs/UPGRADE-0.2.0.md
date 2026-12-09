# NoteVoice 0.2.0 — upgrade analysis

What was compared, what was changed, what is still honestly missing.
Upstreams checked live on 2026-12-08 (not just the vendored copies).

## Upstream state

| Project | Vendored in 0.1.0 | Live on 2026-12-08 |
| --- | --- | --- |
| Meetily | `2166bc6` | `2166bc6` — vendored copy is current |
| Voicebox | `9c300bf` | `6737721` (0.7) — vendored copy was behind |

Voicebox 0.7 added: Qwen VoiceDesign, Qwen CustomVoice, OmniVoice (a 9th
engine), an OpenAI-compatible API, bring-your-own-LLM, and MP3 / M4B
audiobook export. Meetily's extra features (auto-join, calendar, speaker
ID, advanced exports, MCP/CLI/webhooks, self-hosting) are its paid Pro
tier; in the community repo several are listed as "coming soon".

## Implemented in 0.2.0

1. **Three new TTS engine adapters** (`engine/.../providers/tts.py`):
   Qwen CustomVoice (9 preset voices, natural-language delivery
   instructions), Qwen VoiceDesign (voice from a written description),
   OmniVoice (zero-shot cloning, 23 languages, CC-BY-NC flagged in the
   engine description and availability reason). Same adapter contract as
   the existing engines: unavailable with an exact install reason, never
   a silent fallback. NoteVoice now covers all 9 Voicebox engines.
2. **OpenAI-compatible API** (`crates/notevoice-server/src/routes/openai.rs`):
   `POST /v1/audio/speech` and `GET /v1/models`, reusing the existing
   generation queue, with the same auth middleware as `/api/v1`.
3. **Webhook fan-out** (`crates/notevoice-core/src/webhooks.rs`):
   `NOTEVOICE_WEBHOOK_URLS` + optional `NOTEVOICE_WEBHOOK_SECRET`
   (HMAC-SHA256, RFC 4231-verified), events `generation.completed`,
   `generation.failed`, `meeting.summarized`; best-effort, audited on
   failure, never blocks the user request.
4. **54 Kokoro preset voices** seeded (was 20), additive seeding so
   existing databases keep their preset ids.
5. **One-command local run**: `scripts/run-local.sh`, `make local`,
   `make local-demo`, `docs/LOCAL.md`, `.env.local.example`. No Docker,
   loopback only, refuses non-loopback binds, demo mode runs both the
   meeting and the voice pipelines with zero model downloads.
6. `.notevoice-data/` added to `.gitignore` so local recordings,
   transcripts and the generated engine token cannot be committed by
   accident.

## Test results (2026-12-08)

- Python engine: **90 passed, 0 failed** (includes 6 new tests for the
  three new engines).
- Rust workspace: **62 passed, 0 failed** (includes webhook HMAC/payload
  tests, preset-count test, and `/v1` shape, validation and auth tests).
- `scripts/run-local.sh`: `bash -n` clean; `--check` correctly reports
  toolchain and port status. A full live boot needs Rust >= 1.88 on the
  machine (install via rustup — the script prints the exact command).

## Still missing, honestly

- **MP3 / M4B audiobook export** (Voicebox 0.7): the whole pipeline is
  WAV end to end and no MP3 encoder is bundled. `/v1/audio/speech`
  returns a clear 400 for `response_format=mp3`. Adding this means
  bundling or requiring ffmpeg/lame in the engine's story render path.
- **Auto-detect / auto-join meetings and calendar integration**
  (Meetily Pro): not in the upstream community code either, and cloud
  calendar access conflicts with NoteVoice's air-gapped posture. A
  local-only variant (watch for Zoom/Teams/Meet processes, read a local
  .ics file) is the credible next step.
- **Signed desktop / tray app** (both upstreams ship Tauri apps):
  NoteVoice remains a local web console; `make local` is the supported
  way to run it on a personal machine.
- **Real-model quality** still depends on operator-installed weights
  (Whisper/Parakeet/Kokoro/Qwen). The new Qwen/OmniVoice adapters are
  verified through their unavailable/reason paths and upstream call
  shapes; end-to-end synthesis needs the multi-GB weights installed.
