# Security and privacy

## What NoteVoice.ai is trusted with

| Data | Where it lives | Leaves the host? |
| --- | --- | --- |
| Meeting audio | `$DATA/recordings/*.wav` | No |
| Transcripts, summaries, notes | `$DATA/notevoice.db` | No |
| Voice reference samples | `$DATA/voices/*.wav` | No |
| Generated speech | `$DATA/audio/generations/*.wav` | No |
| API keys | SQLite, **SHA-256 hashed only** | No |
| Audit entries | SQLite | No |
| Model weights | `$DATA/models` | Downloaded by you, never by the app |

There is no analytics SDK, no crash reporter, no update checker, no license
server and no remote logging. `grep` the tree for `http` — every URL is loopback
or operator-configured.

## Default posture

- Gateway binds `127.0.0.1:17493`; the engine binds `127.0.0.1:17494` and refuses
  to bind a non-loopback address without `NOTEVOICE_ENGINE_TOKEN`.
- Loopback requests are trusted, which matches a single-user desktop install.
- Setting `NOTEVOICE_REQUIRE_AUTH=true` makes **every** API and MCP request need
  a scoped key. Startup warns if you bind a network interface without it.
- The engine requires `x-notevoice-token` on every inference route when a token
  is configured.
- Exports are rendered from the database, not by the engine, so a compromised
  engine cannot exfiltrate through export.

## Authentication and authorisation

- Keys are `nv_` + 32 hex characters from the operating system CSPRNG
  (`getrandom`), stored as `SHA-256("notevoice-key-v1:" + secret)`. A key is
  never derived from clocks, PIDs or addresses.
- Lookup is by hash index; the plaintext key is never stored, compared or
  logged, and is returned exactly once at creation. The engine token is compared
  with `hmac.compare_digest`.
- Scopes are `read`, `write`, `admin` or `*`. `GET` requires `read`;
  mutations require `write`. Keys, audit, settings writes, model installs and
  offline mode require `admin`. A key can never mint a key with more power
  than `admin` grants.
- **Per-user isolation** (`NOTEVOICE_ISOLATE_USERS=true`, the default in
  `deploy/org`):
  - Rows carry their owner (the key name). Every per-item route checks
    ownership before the handler runs.
  - Another user's id answers `404`, the same as a missing id, so there is no
    existence oracle.
  - Child objects (story clips, voice samples) are bound to the parent in the
    URL.
  - Cloned voices can only be spoken with by their owner.
  - Search, the action tracker, SSE events and MCP tools are filtered the
    same way.
- `last_used_at` is tracked per key so stale keys can be revoked.
- Browser sessions store the key in `localStorage` only when you enter one; it
  never reaches a cookie. Reads and streams may pass `?token=` because
  `EventSource` and `<audio>` cannot set headers; **writes must use the
  `Authorization` header** and a query-string key on a write is rejected.

## Threat model

| Threat | Mitigation |
| --- | --- |
| Another local user reading data | File permissions on the data dir; run the service as a dedicated user |
| Network attacker on the LAN | Bind loopback, or require auth + TLS reverse proxy |
| Malicious website in the same browser (CSRF) | Keyless loopback trust is refused for cross-site `Origin`/`Sec-Fetch-Site`; keyed requests need a bearer header a page cannot read; CORS allows only configured origins/localhost |
| DNS rebinding against the local API or engine | Keyless loopback requests must carry a `Host` that names this machine (gateway and token-less engine, HTTP and WebSocket) |
| One user reading another's meetings on a shared server | Per-user isolation with ownership checks on every item route (404 for foreign ids), scoped lists, search, events and MCP |
| Model supply chain | Catalogue entries are pinned to upstream revisions and SHA-256/git-blob hashes; installs, packs and preloads are verified; custom URLs are refused; tokens are not forwarded across hosts |
| Spoofed client IP behind a proxy | `X-Forwarded-For` is read only from `NOTEVOICE_TRUSTED_PROXIES`, right-most untrusted hop first; Caddy in `deploy/org` replaces client-sent values |
| Desktop key leakage | Organisation mode accepts only `https://` servers and hands the key to the console only on that origin |
| Prompt injection via transcript files | Summaries are generated locally and actions are extracted with deterministic rules; nothing is executed |
| Accidental cloud egress | Offline mode blocks model downloads and cloud LLM providers at the engine; cloud providers are used only when an admin configures them |
| API key leak in logs | Keys are never logged; only names and hashes are stored |
| Audio retention beyond policy | `NOTEVOICE_RETENTION_DAYS` is enforced every six hours (meetings, captures, generations and their files), plus the delete endpoints; backups are yours to rotate |
| API brute force | Failed authentications are counted per peer; 20 in 60 s returns `429` until the window drains |
| Oversized request bodies | One body ceiling for the whole API (`NOTEVOICE_MAX_UPLOAD_MB` + 1 MB), checked before parsing, plus a per-field check in upload handlers |
| Cross-site request forgery from a lookalike host | CORS compares the whole origin against configured values and otherwise allows only exact loopback hosts |
| Information leak through error pages | 5xx responses carry a log reference only; paths, SQL and upstream bodies stay in the server log |

## Gateway hardening (on by default)

| Control | Behaviour |
| --- | --- |
| Security headers | `Content-Security-Policy` (self only, no inline scripts, `frame-ancestors 'none'`), `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Permissions-Policy` (camera/geolocation off), `Cross-Origin-Opener-Policy: same-origin` |
| JSON 404s | Every unknown `/api/**` path answers `{"error":…}` with 404 instead of the console HTML |
| Auth throttling | 20 failed attempts per peer per minute → `429` with `Retry-After: 60` |
| Request budget | One wall-clock deadline per request (`NOTEVOICE_REQUEST_TIMEOUT_SECS`, default 600) → `504`; SSE is exempt |
| Body ceiling | `NOTEVOICE_MAX_UPLOAD_MB` + 1 MB, enforced before deserialisation |
| Correlation ids | Every response carries `x-request-id`; caller-supplied ids are reused only when short and alphanumeric (`-_.`), so headers cannot forge log entries |
| Metrics scope | `/api/v1/metrics` sits behind the same auth middleware as the rest of the API; a `read` key is enough and no paths or secrets are exported |
| Schema guard | The database is stamped with `PRAGMA user_version`; a file from a newer release is refused instead of being written to |
| Opaque failures | 5xx bodies contain `internal error` and a `reference`, never internal detail |
| Graceful shutdown | `SIGTERM`/`SIGINT` drain in-flight requests |
| Key hygiene | The last key cannot be deleted while `NOTEVOICE_REQUIRE_AUTH=true`, so an operator cannot lock themselves out |

## Hardening checklist for production

- [ ] Run as a dedicated non-root user; `chmod 700` the data directory.
- [ ] Set `NOTEVOICE_REQUIRE_AUTH=true`.
- [ ] Set a long random `NOTEVOICE_ENGINE_TOKEN` (same value for gateway + engine).
- [ ] Put Caddy/nginx in front with TLS and client-cert or SSO if users are remote.
- [ ] Restrict the engine port to the gateway container/host only.
- [ ] Rotate keys per team; revoke on offboarding (`DELETE /api/v1/keys/:id`).
- [ ] Decide a retention period and document it; schedule
      `python3 scripts/backup.py --out …` (it verifies with `--verify`) off-box and encrypted.
- [ ] Scrape `/api/v1/metrics` with a `read` key and alert on `5xx` growth,
      `notevoice_auth_failures_total` and `notevoice_inflight_requests`.
- [ ] Set `NOTEVOICE_MAX_CONCURRENCY` to what the host can actually run and
      keep `NOTEVOICE_REQUEST_TIMEOUT_SECS` above your slowest real job.
- [ ] Block egress at the network policy level — the stack does not need it.
- [ ] Review `/api/v1/audit` periodically.

## Air-gapped operation

1. Install the OS packages, Rust/Python deps and model weights on a connected
   staging host, then move them in (wheelhouse + cargo vendor + model files).
2. `make setup` offline needs `pip download`/`pip install --find-links` and
   `cargo vendor`; the runtime itself doesn't require either.
3. Start with `NOTEVOICE_ALLOW_MOCK=1` to validate the workflow, then install
   Whisper/TTS weights from your media.

## Data deletion

- Delete a meeting: transcript, summaries, speakers and notes go with it
  (foreign keys, cascade).
- Delete a voice: its reference sample is unlinked from disk.
- Delete a generation: its WAV is unlinked.
- Deleting the data directory removes everything, including keys and audit.
- Backups and filesystem snapshots are outside the app's control.

## Incident response

1. Revoke all keys (`DELETE /api/v1/keys/:id`) and rotate
   `NOTEVOICE_ENGINE_TOKEN`.
2. Export `/api/v1/audit` and preserve the data directory for forensics.
3. If audio may have leaked, note that only the gateway/engine ever held it —
   check reverse-proxy access logs (the app keeps none).
4. Restore from a known-good backup; the store is a single SQLite file.

## Compliance notes

NoteVoice.ai gives you the technical controls (local processing, retention,
audit, access control, deletion) that GDPR/HIPAA-style programmes need, but it
is **not** a compliance certification. You still need a DPIA, a retention
policy, access reviews and encryption-at-rest for the volume.

## Reporting a vulnerability

Open a private security advisory on the repository or email the maintainers.
Please do not file public issues for exploitable problems. Include the version,
a reproduction and the impact. We aim to respond within five working days.
