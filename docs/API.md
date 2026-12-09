# HTTP API

Base: `http://127.0.0.1:17493/api/v1`

Auth: loopback is trusted unless `NOTEVOICE_REQUIRE_AUTH=true`; then every call
needs `Authorization: Bearer nv_…` (or `?token=` for `<audio>`/SSE URLs).
`GET` needs the `read` scope, mutations need `write`. Keys, audit, settings
writes, model installs, offline mode and `dub/projects/from-path` need
`admin` (`*` includes it). Errors are `{"error": "…"}` with a matching status
code.

**Per-user isolation** (`NOTEVOICE_ISOLATE_USERS=true`): a key's name is its
user. Lists, search, events and MCP return only that user's meetings,
captures, generations, voices, stories, calendar events and dubbing projects.
A request for another user's item by id answers `404`, exactly like a missing
id. Built-in voices are visible to all and editable by admins only. Admin
keys see everything. `/stats`, `/system/info` and `/presence` are admin-only
while isolation is on.

**Keyless loopback** (`NOTEVOICE_REQUIRE_AUTH=false`) is refused with `403`
in two cases: when `Host` does not name this machine (DNS rebinding;
reverse-proxy names go in `NOTEVOICE_ALLOWED_HOSTS`), and when a browser
reports another site (`Origin` that is not the console's own, or
`Sec-Fetch-Site: cross-site`).

Every response carries `x-request-id` (an incoming sane id is echoed) and
`x-response-time-ms`. The request budget is `NOTEVOICE_REQUEST_TIMEOUT_SECS`
(default 600, `0` disables it); an over-budget call returns `504` with
`{"error":"request timed out","budget_seconds":…}`. SSE (`/events`) is exempt.
Throttled authentication returns `429` with `Retry-After`.

## System

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/healthz?deep=true` | Liveness + engine probe + schema version + drain flag (public) |
| GET | `/readyz` | Readiness alias for orchestrators (same payload as `/healthz`) |
| GET | `/system/info` | Version, paths, defaults, stats, export formats |
| GET | `/system/engines` | Engine catalog with availability and reasons |
| GET | `/stats` | Row counts and audio bytes |
| GET | `/metrics` | Prometheus text: requests, status classes, inflight, auth failures, timeouts, storage gauges |
| GET | `/search?q=` | Search meetings, notes and transcript lines |
| GET | `/events` | SSE stream of queue/progress events |
| GET | `/settings` | Key/value settings |
| PATCH | `/settings` | `{ "values": { "summary.provider": "ollama" } }` |
| GET | `/audit` | Recent audit entries |

## Meetings

| Method | Path | Body / notes |
| --- | --- | --- |
| GET | `/meetings?query=&limit=` | List |
| POST | `/meetings` | `{title, language?, platform?, participants?, notes?}` — `participants` is an array of names |
| GET | `/meetings/:id` | `{meeting, segments, speakers, summaries}` |
| PATCH | `/meetings/:id` | `{title?, notes?, language?, status?, ended_at?, participants?}` (`participants` is an array) |
| DELETE | `/meetings/:id` | Cascades transcript, summaries, speakers |
| GET | `/meetings/:id/segments` | Timestamped lines |
| POST | `/meetings/:id/segments` | `{start_ms, end_ms, speaker?, text, source?}` |
| PATCH | `/segments/:id` | `{text?, speaker?}` |
| DELETE | `/segments/:id` | |
| POST | `/meetings/:id/transcribe` | multipart `audio`, `model?`, `language?`, `diarize?` |
| POST | `/meetings/:id/summarize` | `{template?, provider?, model?}` → summary |
| GET | `/meetings/:id/summaries` | History |
| POST | `/meetings/:id/speakers` | `{labels: ["Ada","Grace"]}` |
| GET | `/meetings/:id/export?format=` | `md`, `txt`, `srt`, `vtt`, `json`, `html`, `pdf`, `docx` |

Example:

```bash
curl -X POST localhost:17493/api/v1/meetings \
  -H 'content-type: application/json' \
  -d '{"title":"Platform review","language":"en"}'
```

## Voices

| Method | Path | Body / notes |
| --- | --- | --- |
| GET | `/voices` | Presets + cloned profiles |
| POST | `/voices` | `{name, description?, language?, engine?, persona?, default_effects?, sample_base64?, sample_seconds?}` |
| POST | `/voices/upload` | multipart `sample`, `name`, `language?`, `engine?`, `persona?` |
| POST | `/voices/import` | Same schema as create (portable profile) |
| GET | `/voices/:id` | |
| PATCH | `/voices/:id` | `{name?, description?, persona?, language?, default_effects?}` |
| DELETE | `/voices/:id` | Cloned voices only |
| GET | `/voices/:id/export` | JSON with embedded reference sample |

## Speech synthesis

| Method | Path | Body / notes |
| --- | --- | --- |
| POST | `/tts` | `{text, voice_id?, engine?, effects?, persona?, seed?}` → 202 generation |
| GET | `/generations?limit=&favorites=` | Queue history |
| GET | `/generations/:id` | Status: queued, running, completed, failed |
| GET | `/generations/:id/audio` | WAV (409 while not ready) |
| POST | `/generations/:id/retry` | Re-enqueue |
| POST | `/generations/:id/variation` | `{effects?}` → new take linked by `version_of` |
| PATCH | `/generations/:id/favorite` | `{favorite: true}` |
| DELETE | `/generations/:id` | Removes the WAV |

Effects are `{kind, amount}` with `amount` 0..1. Kinds: `gain`, `lowpass`,
`highpass`, `telephone`, `delay`, `reverb`, `chorus`, `compression`, `robot`,
`pitch`. Preset names can be used as `kind`: `radio`, `robotic`, `echo-chamber`,
`deep-voice`, `podcast`.

```bash
GEN=$(curl -s -X POST localhost:17493/api/v1/tts -H 'content-type: application/json' \
  -d '{"text":"Hello.","effects":[{"kind":"radio","amount":0.5}]}' | jq -r .id)
curl -o hello.wav "localhost:17493/api/v1/generations/$GEN/audio"
```

## Transcription and captures

| Method | Path | Body / notes |
| --- | --- | --- |
| POST | `/transcribe` | multipart `audio`, `model?`, `language?`, `diarize?`, `refine?` → capture |
| GET | `/captures?limit=` | Dictation history |
| PATCH | `/captures/:id` | `{transcript?, refined?}` |
| DELETE | `/captures/:id` | |
| POST | `/captures/:id/retranscribe` | `{model?, language?}` |
| POST | `/captures/:id/refine` | `{level?: "dictation"}` |
| POST | `/captures/:id/speak` | `{voice_id?, engine?, effects?}` → generation |

## Live transcription

| Method | Path | Body / notes |
| --- | --- | --- |
| POST | `/meetings/:id/stream` | multipart `audio` (2 s WAV chunk), `model?`, `language?`, `final?` → partial text + newly persisted segments |

Segments are de-duplicated against the stored transcript and saved as they are
recognised (`source: "live"`), so a crash keeps everything already shown.

```bash
curl -X POST localhost:17493/api/v1/meetings/$ID/stream \
  -F audio=@chunk.wav -F final=true
```

## Meeting chat

| Method | Path | Body |
| --- | --- | --- |
| POST | `/meetings/:id/chat` | `{question, provider?, model?}` → `{answer, citations, grounded, provider}` |

Citations are `{index, start_ms, text}` references into the transcript. The
default reader is deterministic and extractive; pass `provider: "ollama"` or
`"openai-compatible"` to synthesise the answer with a local LLM instead.

## Stories (multi-track timeline)

| Method | Path | Body / notes |
| --- | --- | --- |
| GET | `/stories` | List with status, duration, rendered path |
| POST | `/stories` | `{title, description?, language?}` |
| GET | `/stories/:id` | `{story, clips, tracks}` |
| PATCH | `/stories/:id` | `{title?, description?, language?}` |
| DELETE | `/stories/:id` | Cascades clips and rendered audio |
| GET | `/stories/:id/clips` | Clips ordered by position |
| POST | `/stories/:id/clips` | `{track?, position_ms?, text, voice_id?, engine?, effects?}` |
| PATCH | `/stories/:id/clips/:clip_id` | Edit track, position, text, voice, effects |
| DELETE | `/stories/:id/clips/:clip_id` | |
| POST | `/stories/:id/render` | Synthesises every clip and mixes them into one WAV |
| GET | `/stories/:id/audio` | The rendered WAV (409 until rendered) |

Rendering is synchronous: each clip goes through the TTS queue, is written to
`$DATA/stories/<id>/<clip>.wav`, then all clips are summed at their offsets with
a soft limiter at 24 kHz.

## Voice samples (multi-sample cloning)

| Method | Path | Body / notes |
| --- | --- | --- |
| GET | `/voices/:id/samples` | Every reference clip for a profile |
| POST | `/voices/:id/samples` | multipart `sample` (WAV) → sample row |
| DELETE | `/voices/:id/samples/:sample_id` | Removes the row and the managed file |

The legacy `voices.sample_path` column tracks the newest sample, so old clients
and profile exports keep working. At synthesis time all samples are merged into
one conditioning clip (15 ms gaps, 30 s per clip).

## Model hub

| Method | Path | Body / notes |
| --- | --- | --- |
| GET | `/hub/catalog?kind=&q=&installed=` | Catalogue with size, licence, commercial flag, RAM needs and state |
| GET | `/hub/status` · `/hub/system` | Installed models, disk · machine check and recommended tier |
| POST | `/hub/install` | admin · `{id}` → download job (verified against pinned hashes) |
| GET/DELETE | `/hub/jobs` · `/hub/jobs/:id` | Progress · cancel |
| DELETE | `/hub/models/:id` | admin · delete (shared files kept) |
| GET/POST | `/hub/policy` | Offline mode and download policy (POST is admin) |
| GET/POST | `/hub/packs`, `/hub/packs/export`, `/hub/packs/import`, `/hub/packs/:name`, `/hub/scan` | Model packs for air-gapped machines (POST is admin) |
| GET/POST | `/hub/llm` · `/hub/llm/stop` | Managed llama.cpp server state |
| GET | `/readiness` | Speech / transcription / dictation / writing: state, engine, fix |

## Dubbing, calendar, actions, redaction

| Method | Path | Body / notes |
| --- | --- | --- |
| GET/POST | `/dub/projects` | List (own projects) · multipart upload (video/audio) starts a project |
| POST | `/dub/projects/from-path` | admin · use a file already on the server |
| GET/PATCH/DELETE | `/dub/projects/:id` | Project, lines, takes, exports |
| POST | `/dub/projects/:id/{translate,paste,generate,export}` | Pipeline steps (paste = SRT/VTT/numbered lines) |
| PATCH | `/dub/projects/:id/lines/:line` · POST `…/shorten` | Edit a line · LLM shortening to fit |
| GET | `/dub/projects/:id/files/:name` · `/dub/projects/:id/takes/:line` | Download exports / takes |
| GET | `/dub/languages` · `/dub/jobs/:id` | Languages · job progress |
| POST | `/calendar/import` | `.ics` upload or `{ics}`; recurring events expanded |
| GET | `/calendar/upcoming?days=` · POST `/calendar/:id/start` · DELETE `/calendar` | Upcoming · start meeting from event · clear own imports |
| GET | `/presence` | Meeting apps running / using the microphone on the host |
| GET | `/actions?status=` · PATCH `/actions/:summary/:index` | Cross-meeting action tracker |
| POST | `/redact` | `{text, kinds?}` → redacted text + report |
| POST | `/meetings/:id/redact` · `/meetings/:id/translate` · `/meetings/:id/speakers/rename` | Redact or translate a transcript · rename a speaker |
| GET | `/meetings/:id/export?format=&redact=true&kinds=` | Export with PII removed |
| GET | `/voice-design/starting-points` · POST `/voice-design/describe` | Voice design helpers |

## Models (legacy)

| Method | Path | Body / notes |
| --- | --- | --- |
| GET | `/models` | Inventory, install hints, per-model size, models-dir and disk free |
| POST | `/models/:name/download` | admin — installs the catalogue entry via the model hub; custom URLs are refused |
| POST | `/models/:name/unload` | Frees cached weights, keeps files |

## API keys

| Method | Path | Body |
| --- | --- | --- |
| GET | `/keys` | Names, scopes, last use (never secrets) |
| POST | `/keys` | admin · `{name, scopes?: ["read"|"write"|"admin"]}` → `{key, secret}` once. With isolation on, the name is the user's identity |
| DELETE | `/keys/:id` | Revoke |

## Engine service (internal)

The Python engine listens on `17494` and is normally reached through the
gateway. If you call it directly, send `x-notevoice-token`.

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/health` | Public: native core, engine availability, providers |
| GET | `/engines` | Full catalog |
| POST | `/tts` | JSON → `audio/wav` with `x-notevoice-*` provenance headers |
| POST | `/stt` | multipart → transcript + segments (+ speakers) |
| POST | `/diarize` | multipart → turns + speakers |
| POST | `/llm/summarize` | transcript → Markdown + actions |
| POST | `/llm/refine` | text → cleaned text |
| POST | `/llm/compose` | persona → in-character line |
| POST | `/chunk` | text → chunks |
| GET | `/effects/presets`, `/voices/presets`, `/templates` | Catalogs |

## OpenAI-compatible API (`/v1`)

Same auth posture as `/api/v1` (loopback trust, or a scoped key when
`NOTEVOICE_REQUIRE_AUTH=true`).

- `GET /v1/models` — `{object: "list", data: [{id, object: "model"}]}` listing
  the available TTS engines.
- `POST /v1/audio/speech`: OpenAI-style `{model, input, voice,
  response_format}`.
  - `model` is `tts-1` / `tts-1-hd` (the configured default engine) or any
    NoteVoice engine name.
  - `voice` is a profile id or name, an OpenAI built-in name (alloy, echo,
    fable, onyx, nova, shimmer, aliased to Kokoro voices), or any installed
    engine's built-in voice (a Kokoro id, a Piper voice such as
    `en_US-lessac-medium`, …).
  - `response_format`: `wav`, `mp3`, `opus`, `aac`, `flac` or `pcm`.
  - Markdown in `input` is read as words: no "asterisk", URLs become "a link
    to host".
- `POST /v1/audio/transcriptions` and `/v1/audio/translations`: multipart
  `file`, `model?`, `language?`, `response_format` (`json`, `text`, `srt`,
  `vtt` or `verbose_json` with segments).
- `GET /v1/audio/voices`: every voice `/v1/audio/speech` can name (the
  caller's profiles, presets and OpenAI aliases).

## Webhooks

Set `NOTEVOICE_WEBHOOK_URLS` (comma-separated) to receive
`{event, id, timestamp}` POSTs for `generation.completed`,
`generation.failed` and `meeting.summarized`. With
`NOTEVOICE_WEBHOOK_SECRET` set, deliveries carry
`X-NoteVoice-Signature: sha256=<hmac-sha256 hex>`. Delivery is
best-effort (5 s timeout); failures are logged and audited, never fail
the user request.

## Errors and limits

Errors are always JSON: `{"error": "…"}`. Server-side failures never expose
stack traces, SQL or filesystem paths; they return a short `reference` that
matches the gateway log line for that request.

| Status | When |
| --- | --- |
| `400` | Validation failed (empty text, unknown export format, bad WAV, setting value over 8 KB) |
| `401` | Missing or invalid key, or a query-string key on a write request |
| `403` | Key lacks the scope (`read` for GET/HEAD, `write` for everything else) |
| `404` | Unknown id — and unknown `/api/**` paths answer JSON, never the console HTML |
| `409` | Conflicting state (generation not finished, deleting the last key while auth is on) |
| `413` | Body larger than `NOTEVOICE_MAX_UPLOAD_MB` (+1 MB framing slack) |
| `429` | More than 20 failed authentication attempts from one peer in 60 s |
| `503` | `/healthz` reports the database as unusable |

Read requests (including the SSE stream) may pass `?token=<key>` because
`EventSource` and `<audio>` cannot set headers. Write requests must use
`Authorization: Bearer <key>`; a query-string key on a write is rejected with
`401` rather than silently trusted.
