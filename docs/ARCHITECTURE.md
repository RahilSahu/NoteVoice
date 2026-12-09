# Architecture

## Design constraints

1. **No data leaves the host.** No analytics, no crash reporting, no model
   downloads at runtime, no license checks. The only sockets the gateway opens
   are to the engine URL; the engine opens none (unless you point it at a local
   LLM server).
2. **Loopback by default.** The gateway binds `127.0.0.1:17493`. Exposing it is
   an explicit configuration change, and the process warns if you do it without
   authentication.
3. **Everything is inspectable.** SQLite + WAV files on a plain directory. No
   proprietary store, no per-user secret derivation, no hidden state.
4. **Cheap deploys.** One image with a role-aware entrypoint: both processes in a
   single container to try it, one process per container to run it, and one data
   volume either way.

## Components

### C++ audio core (`native/`)

| Unit | Purpose |
| --- | --- |
| `ring_buffer.cpp` | Lock-free SPSC interleaved float ring buffer for capture threads |
| `resampler.cpp` | 32-tap Kaiser-windowed sinc, polyphase-safe phase blending |
| `vad.cpp` | Energy VAD with adaptive noise floor, hysteresis and hangover |
| `mixer.cpp` | Mic + system mix with ducking, soft-knee limiter, clip reporting |
| `wav.cpp` | RIFF reader (16/24/32-bit PCM, float32) and writers |
| `capi.cpp` | C ABI (`nv_resampler_*`, `nv_vad_*`, `nv_mix_ducked`, `nv_wav_*`) |
| `main.cpp` | `notevoice-audio`: raw PCM on stdin → resample → VAD → JSON events + WAV |

The Python engine loads `libnotevoice_audio.so` through `ctypes` for
resampling and WAV writing, and falls back to NumPy when the library is absent.
The gateway does not link the core: audio work belongs to the audio process, and
keeping the gateway free of DSP makes deployment and testing simpler.

### Rust gateway (`crates/`)

`notevoice-core` is transport-free:

- `config.rs` — environment settings, data paths, bootstrap keys
- `models.rs` — meeting, segment, summary, voice, generation, capture, key
- `db.rs` — SQLite schema and queries (WAL, foreign keys, cascade deletes)
- `engine.rs` — typed client for the Python service, WAV header helpers
- `queue.rs` — serial generation worker with DB-backed state and events
- `export.rs` — Markdown/text/SRT/VTT/JSON/HTML renderers (+ tests)
- `security.rs` — key generation, SHA-256 hashing, constant-time compare, scopes
- `events.rs` — broadcast bus for SSE

`notevoice-server` is the HTTP surface:

- `/api/v1/*` routes, guarded by an auth middleware that trusts loopback unless
  `NOTEVOICE_REQUIRE_AUTH=true`
- `/mcp` JSON-RPC endpoint for agent access
- `/api/v1/events` SSE stream
- static UI served from `ui/` with SPA fallback
- `/healthz` public liveness with optional deep engine probe

`notevoice-cli` (`notevoice`) is a thin HTTP client for scripting and CI.

### Python engine (`engine/`)

FastAPI app with a token gate, exposing `/tts`, `/stt`, `/diarize`,
`/llm/summarize`, `/llm/refine`, `/llm/compose`, `/chunk`, `/engines`,
`/effects/presets`, `/voices/presets`, `/templates`.

- `providers/tts.py` — engine adapters with explicit availability reasons
- `providers/stt.py` — whisper.cpp (subprocess, JSON output), faster-whisper,
  offline demo transcriber
- `providers/llm.py` — extractive summariser, Ollama, OpenAI-compatible, persona
  rewriting, all over loopback HTTP
- `summarize.py` — transcript parsing, sentence scoring, action/decision/risk
  extraction, template rendering
- `diarize.py` — turn detection + spectral feature clustering
- `effects.py` — biquads, comb/allpass reverb, chorus, compressor, ring-mod, pitch
- `chunking.py` — abbreviation/CJK/tag-aware sentence splitter
- `audio.py` — WAV codec, crossfade, duck mix, energy VAD fallback
- `native.py` — ctypes bridge to the C++ core

## Data flow: a meeting

1. Browser records 16 kHz mono WAV via WebAudio, `POST /meetings` creates the row.
2. `POST /meetings/:id/transcribe` forwards the WAV to `/stt`.
3. The engine picks the best available STT backend, runs it, optionally diarizes.
4. The gateway stores segments, derived speakers and the audio file.
5. `POST /meetings/:id/summarize` builds a speaker-labelled transcript, calls
   `/llm/summarize`, and stores Markdown + grounded action items.
6. `GET /meetings/:id/export?format=srt` renders from the database — no engine
   call, so exports work while the engine is down.

## Data flow: speech synthesis

1. `POST /tts` creates a `queued` generation and pushes its id to the serial queue.
2. The worker marks `running`, resolves voice/effects, and calls `/tts`.
3. The engine resolves the requested engine (or falls back to the demo engine
   when allowed), chunks text, synthesises each chunk, resamples, crossfades,
   applies effects and normalises.
4. The gateway writes `audio/generations/<id>.wav`, records duration and sample
   rate, marks `completed`, and publishes an SSE event.
5. On restart, any `running` generation is marked failed with a recoverable
   message; retry re-enqueues it.

## Storage

```
$NOTEVOICE_DATA_DIR/
├── notevoice.db          meetings, segments, summaries, voices, generations,
│                         captures, speakers, api_keys, audit, settings
├── audio/generations/    synthesised WAVs (one per generation id)
├── recordings/           uploaded/recorded meeting audio
├── voices/               cloned reference samples
└── models/               (engine) GGML / ONNX weights, operator-managed
```

Backup = stop the gateway, copy the directory. Restore = copy it back. There is
no external state to reconcile.

## Failure modes

| Failure | Behaviour |
| --- | --- |
| Engine offline | TTS/STT/summaries return 502-style errors; transcripts, exports, search, settings still work |
| Model missing | Engine reports availability and reason; demo engines keep the pipeline testable |
| Crash mid-generation | Row stays `running`; startup marks it failed; retry works |
| Restart mid-meeting | Segments are already persisted per line |
| Database locked | WAL mode, short transactions, single writer per process |

## Security boundaries

- Browser → gateway: same origin, optional bearer key; CORS limited to
  configured origins and localhost.
- Gateway → engine: loopback or Docker-network only, shared token header.
- Engine → models/LLM: local files or loopback HTTP.
- Nothing else.

See [SECURITY.md](SECURITY.md) for the threat model and hardening checklist.
