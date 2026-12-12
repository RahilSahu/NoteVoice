# NoteVoice.ai

**Private meeting notes, transcription, dictation and a voice studio. It runs
on your own computer or your company's server, with open-source models and no
cloud.**

Version 0.3.0 · MIT licence · Windows, macOS, Linux, Docker

[![M8ven Score](https://m8ven.ai/badge/mcp/rahilsahu-notevoice-fqy26k?v=8dc799c96cc16ce1c800e94b36b80a24)](https://m8ven.ai/mcp/rahilsahu-notevoice-fqy26k?s=readme)

NoteVoice combines two open-source projects into one product and extends both:
[Meetily](https://github.com/Zackriya-Solutions/meetily) (AI meeting
assistant) and [Voicebox](https://github.com/jamiepine/voicebox) (local voice
studio). Both upstream codebases are included in `upstream/` for reference.

---

## What it does

### Meetings
- **Record** any call (Zoom, Teams, Meet, Webex, Slack, …) or import an
  audio or video file.
- **Live transcription** on your machine with Whisper or Parakeet, plus
  speaker labels (rename "Speaker 1" to a real name).
- **AI summaries** with templates (standard, stand-up, client call, interview, retro, 1:1)
  or your own. Summaries come from a local LLM, Ollama, or a cloud provider
  if an admin enables one.
- **Ask questions** about one meeting or all of them ("what did we decide on
  pricing?").
- **Action items** collected across meetings, tracked as open, done or
  dropped.
- **Calendar**: import an `.ics` file to see upcoming meetings and start
  recording from one. No cloud calendar sign-in.
- **Meeting detection**: notices when a meeting app starts using the
  microphone and offers to record.
- **Crash-safe**: a recording survives a browser crash or reload.
- **Export** to Markdown, PDF, DOCX, HTML, JSON, SRT or VTT, optionally with personal
  data (emails, phone numbers, card numbers, Aadhaar, API keys) removed.
- **Translate** a transcript into another language.

### Voice studio
- **Text to speech**: Kokoro (54 voices), Piper (190 voices in 58 languages,
  including Hindi), plus Qwen3-TTS, Chatterbox and others for those who
  install PyTorch.
- **Voice cloning** from a short sample (with consent), and **voice design**
  from a text description.
- **Stories**: multi-voice audio and audiobooks, exported as MP3, M4B with
  chapters, FLAC, Opus or WAV.
- **Dubbing**: give it a video, and it transcribes, translates, re-voices,
  fits timing and mixes the new speech under the original. The result is an
  MP4 with subtitles.

### Dictation
- Press **`Ctrl+Shift+Space`** anywhere and speak. The text is cleaned up
  ("um", stutters, self-corrections) and typed into whatever app you are in.

### Models and privacy
- **Model hub** with 231 open models. Every download is checked against a
  pinned checksum.
- **Offline mode**: one switch blocks every download and cloud call.
- **Model packs**: move models to air-gapped machines by USB.
- Everything (audio, transcripts, voices) stays on your disk or your
  company's server.

### For companies
- **Organisation server**:
  - HTTPS with one key per employee; each person sees **only their own
    data**.
  - Nightly backups, audit log, retention rules.
  - Corporate proxy support; optional GPU.
- **Endpoints**: the Windows app connects to the server through Group Policy
  or Intune.
- **Developer and agent access**:
  - REST API.
  - OpenAI-compatible speech and transcription API.
  - MCP server with 13 tools for AI agents.

---

## Screenshots

The web console, running locally in Docker. Everything shown is on-device: no account, no cloud.

![Home: your local meeting and voice workspace](docs/screenshots/home.png)

![Voices: presets and cloned voices with personas](docs/screenshots/voices.png)

![Models: open-source models on this machine, download, verify, go offline](docs/screenshots/models.png)

![Models catalogue: writing models, runtime, and offline model packs](docs/screenshots/models-catalogue.png)

## How it's built

```
 Desktop app (Tauri)  ·  Browser console  ·  CLI  ·  MCP / OpenAI clients
                              │
                 Gateway (Rust) — API, auth, storage (SQLite), exports
                              │
                 Engine (Python) — speech-to-text, text-to-speech, LLM, dubbing
                              │
                 Audio core (C++) — capture, resampling, voice activity
```

---

## Get started

| I want to… | Go to |
| --- | --- |
| Install it | **[INSTALL.md](INSTALL.md)** |
| Learn how to use it | **[INSTRUCTIONS.md](INSTRUCTIONS.md)** |
| Run it for my whole company | [deploy/org/README.md](deploy/org/README.md) |
| Connect employee laptops | [deploy/endpoint/README.md](deploy/endpoint/README.md) |
| Read every option and the API | [docs/REFERENCE.md](docs/REFERENCE.md), [docs/API.md](docs/API.md) |
| See what changed | [CHANGELOG.md](CHANGELOG.md) |

Quickest start on Windows: run **`NoteVoice_0.3.0_x64-setup.exe`**. When it
opens, follow the setup screen to download the starter models.

**Docker quick start:** `./scripts/docker-up.sh` generates `.env`, builds
the image, starts the stack and prints your key. Or run the
single-container mode directly:

```bash
docker build -t notevoice:0.3.0 .
docker run -d --name notevoice -p 127.0.0.1:17493:17493 \
  -e NOTEVOICE_API_KEY=<your key> -v notevoice-data:/data notevoice:0.3.0
```

Then open **http://127.0.0.1:17493** and sign in with the key. Full setup
options are in [INSTALL.md](INSTALL.md).

---

## Status

Tested on Linux: all test suites, real models, the Docker setups end to end,
and the Linux app. The Windows installer is built but has **not yet been run
on a real Windows PC**. Test it on one machine before rolling it out. The
installers are not yet code-signed. See
[docs/REFERENCE.md → Status and honest limitations](docs/REFERENCE.md#status-and-honest-limitations).

## Licence

MIT. Bundled models and components keep their own licences, which the Models
page shows for each one. Third-party notices: [docs/REFERENCE.md](docs/REFERENCE.md#license-and-attribution).
