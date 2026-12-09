# Using NoteVoice.ai

Setup is in [INSTALL.md](INSTALL.md). This guide covers daily use.

Open NoteVoice from the Start menu or tray, or go to
**http://127.0.0.1:17493** (or your company's address). The left menu has
every page:

| Page | What it's for |
| --- | --- |
| **Home** | Status of each feature, recent meetings, upcoming calendar |
| **Record** | Record a meeting live, or import an audio/video file |
| **Meetings** | Transcripts, summaries, questions, exports |
| **Captures** | Dictations and quick transcriptions |
| **Actions** | Action items from all meetings |
| **Voices** | Voice profiles: presets, clones, designed voices |
| **Studio** | Type text, get speech |
| **Stories** | Multi-voice audio and audiobooks |
| **Dubbing** | Translate and re-voice a video |
| **Models** | Install or remove models, offline mode |
| **Settings** | AI provider, templates, keys, privacy, audit |

`Ctrl+K` searches everything.

---

## First run checklist

1. **Home → status cards.** Speech, Transcription, Dictation and Writing help
   should say **Ready**. If one says *Demo engine only* or *Not installed*,
   click its button (e.g. *Get Whisper base.en*).
2. **Models** (optional): pick better models, such as *Whisper large-v3-turbo*
   for accuracy or *Qwen3 4B* for better summaries. The **Recommended** tab
   suits your PC.
3. **Models → Offline mode** switch: turn it on if nothing may ever leave
   the machine.

---

## Record a meeting

1. **Record** → choose your **microphone** (remembered next time).
2. Type a title (optional) → **Start recording**.
3. Speak. Live captions appear as you talk.
4. **Stop**. The meeting opens with its full transcript.

**Meeting detection:** when Zoom, Teams, Webex, Slack and similar apps start
using the mic, the desktop app (Windows/Linux) shows a notification. Click it
to record.

**Import a recording:** Record → **Or import a recording** → choose the file
(MP3, M4A, WAV, …).

**From the calendar:** Home → Upcoming → **Import .ics** (export it from
Outlook, Google or Apple Calendar), then press **Start** next to a meeting.

**If the browser crashes mid-meeting:** reopen NoteVoice. A banner offers to
**Recover** the recording, and nothing is lost.

---

## Work with a meeting

Open **Meetings** → click a meeting.

| Want | Do |
| --- | --- |
| Summary | **Summarize** → choose a template (Standard, Standup, Client call, Interview, Retro, One-on-one) |
| Name the speakers | Click **Speaker 1** → type the real name (renames everywhere) |
| Ask a question | Use the **Ask** box: *"What did we decide about pricing?"* Answers cite the transcript |
| Translate | **Translate…** → choose a language |
| Remove personal data | **Redact…** → tick emails, phones, card numbers, Aadhaar, API keys… |
| Export | **Export** → Markdown, PDF, DOCX, HTML, JSON, SRT, VTT (tick *Redact* to remove personal data) |
| Action items | They appear on the **Actions** page. Mark each one **Done** or **Dropped** |

Summaries use the AI provider set in **Settings → AI provider**: the built-in
local model (default), Ollama, an OpenAI-compatible server, or a cloud
provider. Cloud providers never run in offline mode.

**Custom summary template:** Settings → Summary templates → enter a name and
sections → **Add template** → choose it when summarizing.

---

## Dictation (type with your voice)

1. Put the cursor in any app (email, Word, browser, …).
2. Press **`Ctrl+Shift+Space`** and speak.
3. Press **`Ctrl+Shift+Space`** again. The cleaned-up text is typed where
   your cursor is.

Your clipboard is restored afterwards. Every dictation is also saved in
**Captures**. If another app uses the shortcut, choose **Dictate** from the
tray menu.

---

## Text to speech

**Studio:**
1. Type or paste text.
2. Pick a **voice**: Kokoro presets, Piper voices (58 languages, including
   Hindi `hi_IN-pratham`), or your own.
3. Add effects if you like → **Generate**. Each run is kept as a take.
4. Play it, or **Download** as WAV, MP3, Opus, FLAC or AAC.

**Clone a voice** (only with the speaker's consent): Voices → **Create a
voice** → name it → choose a cloning engine (*qwen3-tts (clone)* or
*chatterbox*) → add a clean 10–30 s **Reference sample** → **Create voice**.
Cloning engines need PyTorch; see [docs/MODELS.md](docs/MODELS.md).

**Design a voice:** Voices → **Create a voice** → pick a starting point
(narrator, news anchor, villain, …) or fill in **Describe the voice**: *"warm,
calm female voice, slight Indian English accent"*.

**Stories and audiobooks:** Stories → **New story** → add lines and choose a
voice for each → **Render** → download as **M4B** (audiobook with chapters),
MP3 or WAV.

---

## Dub a video

1. **Dubbing → New project** → upload a video or audio file.
2. **Analyse.** It transcribes and finds the speakers.
3. **Translate** with the AI, or **Paste** your own SRT/VTT subtitles.
4. Choose a **voice** per speaker: a preset, or a clone of the original
   speaker (requires their consent).
5. **Generate.** Lines that run too long are sped up slightly or flagged
   for you to **Shorten**.
6. **Export:** MP4 (new speech mixed under the original), WAV, MP3, SRT, VTT
   or TXT.

---

## Models and offline use

- **Install:** Models → find a model → **Install**. A progress bar shows
  downloads, and they resume if interrupted.
- **Remove:** Models → **Delete** (files shared with another model are
  kept).
- **Offline mode:** use the switch on the Models page or the tray menu.
  While it is on, nothing is downloaded and no cloud AI is used.
- **Move models to an offline PC:**
  1. On a connected PC: Models → model packs → **Export selected** → copy the
     `.nvpack` file.
  2. On the offline PC: Models → **Import pack**. Every file is verified.

From the command line:
```bash
notevoice models list
notevoice models pull whisper-cpp-large-v3-turbo-q5_0
notevoice offline on
```

---

## Company server: for users

1. Open `https://notevoice.yourco.com`, or the Windows app if IT set it up.
2. When it says *This gateway needs an API key*, paste the key IT gave you.
   It is stored on this device only.
3. Everything works as above. **Your meetings, voices and captures are
   visible only to you** (and to admins).

Don't share your key. If it leaks, ask IT to revoke it; your data is kept.

## Company server: for admins

Run these on the server, in `deploy/org`:

| Task | Command |
| --- | --- |
| Add a user | `docker compose exec gateway notevoice keys create name@yourco.com` |
| Add an admin | `… keys create ops@yourco.com --scope admin` |
| List / revoke keys | `… notevoice keys` · `… notevoice keys revoke <id>` |
| Install models | `… notevoice setup --tier balanced` or `… notevoice models pull <id>` |
| Block all internet use | `… notevoice offline on` |
| Health check | `… notevoice doctor` |
| Logs | `docker compose logs -f gateway engine` |
| Back up now | `docker compose run --rm backup python /app/backup.py` |
| Restore | `docker compose stop gateway engine && docker compose run --rm backup python /app/backup.py --restore /backups/<file>.tar.gz && docker compose start engine gateway` |
| Update | Replace the files with the new release, then `docker compose build && docker compose up -d` |

Backups run every night at 02:30 UTC into `deploy/org/backups/` (kept 14
days). Copy that folder to your backup system. The audit log is under
Settings → Audit log.

---

## For developers and AI agents

- **Command line:** `notevoice --help`. Point it at a server with
  `NOTEVOICE_URL` and `NOTEVOICE_API_KEY`.
- **REST API:** `/api/v1/…`. See [docs/API.md](docs/API.md).
- **OpenAI-compatible** (works with OpenAI SDKs):
  ```bash
  curl -H "Authorization: Bearer $KEY" http://127.0.0.1:17493/v1/audio/speech \
    -d '{"model":"kokoro","voice":"af_heart","input":"Hello","response_format":"mp3"}' -o hi.mp3
  curl -H "Authorization: Bearer $KEY" http://127.0.0.1:17493/v1/audio/transcriptions \
    -F file=@meeting.m4a -F response_format=srt
  ```
- **MCP for AI agents** (Claude Desktop, Cursor, …): `http://127.0.0.1:17493/mcp`
  with 13 tools (search meetings, get transcripts, summarize, speak, action
  items, redact, …). See [docs/MCP.md](docs/MCP.md).

---

## Where your data lives

| Setup | Location |
| --- | --- |
| Windows app | `%LOCALAPPDATA%\ai.notevoice.desktop` |
| macOS app | `~/Library/Application Support/ai.notevoice.desktop` |
| Linux app | `~/.local/share/ai.notevoice.desktop` |
| Docker | the `notevoice-data` volume (`/data` in the container) |
| Org server | the `notevoice-org_data` volume plus `deploy/org/backups/` |

**Delete old data automatically:** set `NOTEVOICE_RETENTION_DAYS=90` (in
`.env` on servers). Settings shows the current retention.

---

## Troubleshooting

| Problem | Fix |
| --- | --- |
| A Home card isn't Ready | Click its button to install the missing model |
| Transcript is poor | Install a bigger Whisper model (small or large-v3-turbo) and pick it in Settings |
| Summaries are basic | Install a local LLM (Qwen2.5 1.5B or Qwen3 4B) or set an AI provider in Settings |
| No live captions | Check the microphone choice on Record, and allow mic access in the OS |
| Dictation doesn't paste (macOS) | Allow Accessibility for NoteVoice; the text is still on the clipboard |
| "Not found" for a meeting you can see a link to | On a company server, it belongs to another user |
| Slow on an old PC | Use the *light* tier: Models → Recommended |

Logs: the desktop app logs to the terminal it starts from. For Docker, use
`docker logs notevoice`. More help:
[docs/REFERENCE.md](docs/REFERENCE.md).
