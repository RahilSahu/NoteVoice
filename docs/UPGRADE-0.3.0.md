# Upgrading from 0.2.x to 0.3.0

Back up first (`cp notevoice.db notevoice.db.bak`, or
`python deploy/org/backup.py`), then start 0.3.0 on the same data
directory. The database migrates in place (schema 2 → 3), and opening it
again is a no-op. An older build refuses to open a newer database rather than
corrupt it.

## Behaviour changes to review

| Change | Before | Now | What to do |
| --- | --- | --- | --- |
| Model downloads | off unless `NOTEVOICE_ALLOW_MODEL_DOWNLOAD=1` | on, but only when someone installs a model; files are verified against pinned checksums | set `NOTEVOICE_ALLOW_MODEL_DOWNLOAD=0` to forbid, or turn on offline mode |
| Custom download URLs | `POST /models/:name/download {"url":…}` fetched any URL | refused (400); only catalogue entries install | use the catalogue, a mirror (`NOTEVOICE_HF_ENDPOINT`) or a model pack |
| Admin scope | `write` keys could manage keys and settings | keys, audit, settings writes, model installs and offline mode need `admin` (`*` still includes it) | give operators an `admin` key |
| Key minting | a `write` key could create a `*` key | refused (403) | — |
| Secret settings | returned in full | masked as `••••last4` | re-enter to change |
| Persona rewrite | the queue rewrote text with the voice's persona implicitly | only when the request sets `persona: true` | set it explicitly where wanted |
| Keyless loopback | any local web page could call the API | `Host` must name this machine, and cross-site `Origin`/`Sec-Fetch-Site` are refused | behind a local reverse proxy, set `NOTEVOICE_ALLOWED_HOSTS` or use a key |
| Docker placeholder audio | `NOTEVOICE_ALLOW_MOCK=true` | `false` in the image: requests fail with "install a model" | install models, or set it back to `true` for demos |
| Docker extras | none by default | `local` runtimes built in; ffmpeg included | — |

## New, opt-in

- `NOTEVOICE_ISOLATE_USERS=true`: per-user data on shared servers (on by
  default in `deploy/org`). Rows created before 0.3 have no owner and are
  visible to admins only, so reassign or export them as an admin.
- `NOTEVOICE_TRUSTED_PROXIES`: real client IPs behind a reverse proxy.
- `NOTEVOICE_OFFLINE`, `NOTEVOICE_HF_ENDPOINT`, `NOTEVOICE_HF_TOKEN`,
  `NOTEVOICE_EXTRA_CA_FILE`, `NOTEVOICE_MAX_DUB_UPLOAD_MB`.
- Desktop organisation mode: `NOTEVOICE_SERVER_URL` / `NOTEVOICE_SERVER_KEY`,
  Windows policy, or `server.json`.

## API additions (all additive)

`/api/v1/hub/*` (catalogue, install, jobs, policy, packs, scan, llm),
`/api/v1/readiness`, `/api/v1/dub/*`, `/api/v1/calendar/*`,
`/api/v1/presence`, `/api/v1/actions`, `/api/v1/redact`,
`/api/v1/meetings/:id/{redact,translate,speakers/rename}`,
`/api/v1/voice-design/*`, plus these OpenAI-compatible routes:
`/v1/audio/transcriptions`, `/v1/audio/translations`, `/v1/audio/voices`.
New MCP tools: `notevoice_list_actions`, `notevoice_upcoming_meetings`,
`notevoice_redact`, `notevoice_readiness`, `notevoice_list_models`,
`notevoice_dub_status`.
