# Upstream source copies

These two directories are **complete, unmodified copies** of the open-source
projects NoteVoice.ai is built from. They are kept in-tree so the feature work
can be audited line by line against the originals, and so the whole thing ships
as one archive.

| Directory | Upstream | Commit | Licence |
| --- | --- | --- | --- |
| `meetily/` | [Zackriya-Solutions/meetily](https://github.com/Zackriya-Solutions/meetily) | `2166bc6` (2026-11-14) | MIT (see `meetily/LICENSE.md`) |
| `voicebox/` | [jamiepine/voicebox](https://github.com/jamiepine/voicebox) | `6737721` (2026-12-08) | MIT (see `voicebox/LICENSE`) |

Both licences are reproduced verbatim in their directories and are compatible
with this project's MIT licence. Nothing in either tree has been edited; every
change NoteVoice makes lives in `native/`, `crates/`, `engine/` and `ui/`.

Both copies were checked file-for-file against those commits: 548 files in
`meetily/` and 814 in `voicebox/`, no files missing, none extra, identical
contents. `upstream/README.md` (this file) is the only addition.

## What these are, and what they are not

They are **reference implementations, not build inputs**. `meetily/` is a
Tauri + Next.js + Python desktop app, `voicebox/` is a Tauri + React + Python voice
studio; neither can be linked into this C++/Rust/Python stack, and neither
`make` target or Docker stage reads these directories (they are also excluded
from the Docker build context via `.dockerignore`). Keeping them here costs
archive size, not build time.

```
meetily/    backend/  (FastAPI + whisper + summarisation)
            frontend/ (Next.js UI, Tauri shell)
voicebox/   backend/  (FastAPI: TTS engines, STT, dubbing, MCP)
            app/ web/ tauri/ (React UI and desktop shell)
```

## How the product uses them

| NoteVoice area | Comes from | How it was re-implemented |
| --- | --- | --- |
| Meeting capture, transcript, summaries, action items | Meetily | `engine/` FastAPI services + `crates/notevoice-core` store and exports |
| Local Whisper / model management / diarisation | Meetily | Python providers with a deterministic demo fallback |
| Audio pipeline (VAD, resampling, ducking) | Meetily's recorder | `native/` C++ core with a C ABI and a streaming CLI |
| Voice profiles, cloning, effects, takes, favourites | Voicebox | `engine/` TTS providers + `crates/notevoice-server` generations API |
| Story timeline (multi-clip composition) | Voicebox | `notevoice-core` story renderer + PDF/DOCX/WAV output |
| Console look and feel | both | `ui/`: Meetily's workspace/archive layout, Voicebox's studio and voice grid, rebuilt as one warm, keyboard-driven console |
| Model downloads and management (0.3) | both | `engine/notevoice_engine/hub/`: one checksum-pinned catalogue for STT, TTS, LLM and runtimes, with packs, mirrors and offline mode |
| Built-in local LLM (llama-helper) (0.3) | Meetily | managed llama.cpp server from the catalogue (`hub/runtime.py`) |
| Dubbing (0.3) | Voicebox | `engine/notevoice_engine/dub.py` + `routes/dub.rs` + Dubbing page |
| Meeting detection, calendar, recovery, device picker (0.3) | Meetily | `presence.rs`, `calendar.rs`, IndexedDB recovery and mic picker in `ui/app.js` |
| Tauri desktop shell, tray, global dictation (0.3) | both | `desktop/src-tauri/`: Tauri 2 shell embedding the same gateway and console |
| OpenAI-compatible audio API, MCP tools, voice design (0.3) | Voicebox | `routes/openai.rs`, `routes/mcp.rs`, `voice_design.py` |

Since 0.3, NoteVoice ships both forms: a desktop app like the upstreams, and a
headless service that runs the same console on a server, in a container or as
an organisation deployment with per-user isolation.

## Refreshing a copy

```bash
git clone --depth 1 https://github.com/Zackriya-Solutions/meetily /tmp/meetily
rm -rf upstream/meetily && mkdir upstream/meetily
(cd /tmp/meetily && tar --exclude=.git -cf - .) | (cd upstream/meetily && tar -xf -)
# repeat for voicebox, then update the commit column above
```
