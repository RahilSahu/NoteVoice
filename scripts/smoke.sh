#!/usr/bin/env bash
# End-to-end smoke test: boots the engine and gateway on temporary ports and a
# throwaway data directory, then exercises the whole product surface.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

GATEWAY_PORT="${GATEWAY_PORT:-17593}"
ENGINE_PORT="${ENGINE_PORT:-17594}"
DATA="$(mktemp -d)"

export NOTEVOICE_DATA_DIR="$DATA"
export NOTEVOICE_MODELS_DIR="$DATA/models"
# Unroutable model host: the smoke run must never download anything.
export NOTEVOICE_HF_ENDPOINT="http://127.0.0.1:9"
export NOTEVOICE_UI_DIR="$ROOT/ui"
export NOTEVOICE_ENGINE_URL="http://127.0.0.1:$ENGINE_PORT"
export NOTEVOICE_ENGINE_TOKEN="smoke-token"
export NOTEVOICE_ENGINE_HOST="127.0.0.1"
export NOTEVOICE_ENGINE_PORT="$ENGINE_PORT"
export NOTEVOICE_BIND="127.0.0.1:$GATEWAY_PORT"
export NOTEVOICE_ALLOW_MOCK=1
export NOTEVOICE_SUMMARY_PROVIDER=local
export NOTEVOICE_NATIVE_LIB="${NOTEVOICE_NATIVE_LIB:-$ROOT/native/build/libnotevoice_audio.so}"

pass=0
fail=0

check() {
  if [[ "$1" == "$2" ]]; then
    echo "  ok   $3"
    pass=$((pass + 1))
  else
    echo "  FAIL $3 (want '$2', got '$1')"
    fail=$((fail + 1))
  fi
}

contains() {
  if [[ "$1" == *"$2"* ]]; then
    echo "  ok   $3"
    pass=$((pass + 1))
  else
    echo "  FAIL $3 (missing '$2')"
    fail=$((fail + 1))
  fi
}

cleanup() {
  [[ -n "${GATEWAY_PID:-}" ]] && kill "$GATEWAY_PID" 2>/dev/null || true
  [[ -n "${ENGINE_PID:-}" ]] && kill "$ENGINE_PID" 2>/dev/null || true
  wait 2>/dev/null || true
  rm -rf "$DATA"
}
trap cleanup EXIT

wait_for() {
  for _ in $(seq 1 160); do
    if curl -sf "$1" >/dev/null 2>&1; then return 0; fi
    sleep 0.25
  done
  echo "timed out waiting for $1" >&2
  echo "--- gateway log" >&2; tail -40 "$DATA/gateway.log" >&2 || true
  echo "--- engine log" >&2; tail -30 "$DATA/engine.log" >&2 || true
  exit 1
}

jsonfield() {
  python3 -c 'import json,sys; print(json.load(sys.stdin)[sys.argv[1]])' "$1"
}

echo "booting engine and gateway…"
engine/.venv/bin/python -m notevoice_engine >"$DATA/engine.log" 2>&1 &
ENGINE_PID=$!
cargo run --quiet -p notevoice-server >"$DATA/gateway.log" 2>&1 &
GATEWAY_PID=$!

wait_for "http://127.0.0.1:$ENGINE_PORT/health"
wait_for "http://127.0.0.1:$GATEWAY_PORT/healthz"
BASE="http://127.0.0.1:$GATEWAY_PORT/api/v1"
JSON=(-H 'content-type: application/json')

echo "system"
INFO=$(curl -s "$BASE/system/info")
contains "$INFO" '"notevoice.ai"' "system info"
contains "$(curl -s "http://127.0.0.1:$GATEWAY_PORT/")" '<title>NoteVoice' "console served"
contains "$(curl -s "http://127.0.0.1:$GATEWAY_PORT/")" 'data-view="stories"' "stories view served"
contains "$INFO" '"pdf"' "pdf in export formats"
contains "$(curl -s "$BASE/system/engines")" '"kokoro"' "engine catalog proxied"
contains "$(curl -s "$BASE/stats")" '"meetings"' "stats"

echo "meetings"
MEETING=$(curl -s -X POST "$BASE/meetings" "${JSON[@]}" -d '{"title":"Smoke review","language":"en"}')
MID=$(echo "$MEETING" | jsonfield id)
contains "$MEETING" 'Smoke review' "meeting created"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/meetings/$MID/segments" "${JSON[@]}" \
  -d '{"start_ms":0,"end_ms":2000,"speaker":"Ada","text":"We decided to keep recordings on-premises."}')" 201 "segment added"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/meetings/$MID/segments" "${JSON[@]}" \
  -d '{"start_ms":2000,"end_ms":5000,"speaker":"Grace","text":"I will prepare the audit summary by Friday."}')" 201 "second segment added"
contains "$(curl -s "$BASE/meetings/$MID")" '"segments"' "meeting detail"
check "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/meetings/does-not-exist")" 404 "missing meeting is 404"

# The console edits and deletes transcript lines in place.
SEG=$(curl -s -X POST "$BASE/meetings/$MID/segments" "${JSON[@]}" \
  -d '{"start_ms":9000,"end_ms":9500,"speaker":"Ada","text":"Line to edit from the console."}')
SEGID=$(echo "$SEG" | jsonfield id)
check "$(curl -s -o /dev/null -w '%{http_code}' -X PATCH "$BASE/segments/$SEGID" "${JSON[@]}" \
  -d '{"speaker":"Ada","text":"Edited line from the console."}')" 200 "segment edit accepted"
contains "$(curl -s "$BASE/meetings/$MID")" 'Edited line from the console.' "edited line persisted"
check "$(curl -s -o /dev/null -w '%{http_code}' -X DELETE "$BASE/segments/$SEGID")" 200 "segment delete accepted"
contains "$(curl -s "$BASE/meetings/$MID")" '"segments"' "meeting detail after delete"

echo "search"
contains "$(curl -s "$BASE/search?q=audit")" '"hits"' "full-text search"
contains "$(curl -s "$BASE/search?q=audit")" '"meeting_id"' "search hits carry a meeting id"
check "$(curl -s "$BASE/search?q=%20" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["hits"]))')" 0 "blank search returns no hits"

echo "summary + export"
SUMMARY=$(curl -s -X POST "$BASE/meetings/$MID/summarize" "${JSON[@]}" -d '{"template":"standard"}')
contains "$SUMMARY" 'Action items' "summary generated"
contains "$SUMMARY" '"actions"' "action items extracted"
MD=$(curl -s "$BASE/meetings/$MID/export?format=md")
contains "$MD" '# Smoke review' "markdown export"
contains "$MD" 'Grace' "export includes speakers"
contains "$(curl -s "$BASE/meetings/$MID/export?format=srt")" '00:00:00,000 --> 00:00:02,000' "srt export"
contains "$(curl -s "$BASE/meetings/$MID/export?format=vtt")" 'WEBVTT' "vtt export"
contains "$(curl -s "$BASE/meetings/$MID/export?format=html")" '<!doctype html>' "html export"
check "$(curl -s "$BASE/meetings/$MID/export?format=pdf" | head -c 8)" "%PDF-1.4" "pdf export"
check "$(curl -s "$BASE/meetings/$MID/export?format=docx" | head -c 2)" "PK" "docx export"

echo "voice profiles"
contains "$(curl -s "$BASE/voices")" '"is_preset":true' "preset voices seeded"
VOICE=$(curl -s -X POST "$BASE/voices" "${JSON[@]}" \
  -d '{"name":"Smoke clone","language":"en","engine":"mock","persona":"A calm reviewer."}')
VID=$(echo "$VOICE" | jsonfield id)
contains "$VOICE" 'Smoke clone' "voice profile created"
contains "$(curl -s "$BASE/voices/$VID/export")" 'notevoice.voice.v1' "voice profile export"

echo "speech synthesis"
GEN=$(curl -s -X POST "$BASE/tts" "${JSON[@]}" \
  -d "{\"text\":\"Hello from NoteVoice. This runs entirely on this machine.\",\"voice_id\":\"$VID\",\"effects\":[{\"kind\":\"radio\",\"amount\":0.5}]}")
GID=$(echo "$GEN" | jsonfield id)
contains "$GEN" '"queued"' "generation queued"
STATUS=""
for _ in $(seq 1 160); do
  STATUS=$(curl -s "$BASE/generations/$GID" | jsonfield status)
  [[ "$STATUS" == "completed" || "$STATUS" == "failed" ]] && break
  sleep 0.5
done
check "$STATUS" "completed" "generation completed through the queue"
curl -s -o "$DATA/gen.wav" "$BASE/generations/$GID/audio"
check "$(head -c 4 "$DATA/gen.wav")" "RIFF" "generated audio is a WAV"
check "$(python3 -c 'import os,sys; print(1 if os.path.getsize(sys.argv[1]) > 44 else 0)' "$DATA/gen.wav")" 1 "wav has audio payload"
VARIATION=$(curl -s -X POST "$BASE/generations/$GID/variation" "${JSON[@]}" -d '{"effects":[{"kind":"reverb","amount":0.4}]}')
contains "$VARIATION" '"version_of"' "new take linked to source"
contains "$(curl -s "$BASE/generations?limit=5")" "$GID" "generation history"

echo "transcription + diarization"
engine/.venv/bin/python - "$DATA/speech.wav" <<'PY'
import sys
import numpy as np
from notevoice_engine.audio import wav_bytes

rate = 16000
silence = np.zeros(int(0.35 * rate), dtype=np.float32)
t = np.arange(int(0.9 * rate), dtype=np.float32) / rate
tone = (0.35 * np.sin(2 * np.pi * 300 * t)).astype(np.float32)
with open(sys.argv[1], "wb") as handle:
    handle.write(wav_bytes(np.concatenate([silence, tone, silence]), rate))
PY
CAPTURE=$(curl -s -X POST "$BASE/transcribe" -F "audio=@$DATA/speech.wav" -F "refine=true")
contains "$CAPTURE" '"transcript"' "dictation capture"
CID=$(echo "$CAPTURE" | jsonfield id)
contains "$(curl -s "$BASE/captures/$CID/transcript?format=srt")" '-->' "capture exported as SRT"
contains "$(curl -s "$BASE/captures/$CID/transcript?format=vtt")" 'WEBVTT' "capture exported as VTT"
OPENAI_STT=$(curl -s -X POST "http://127.0.0.1:$GATEWAY_PORT/v1/audio/transcriptions" -F "file=@$DATA/speech.wav" -F "model=whisper-1" -F "response_format=verbose_json")
contains "$OPENAI_STT" '"segments"' "OpenAI-compatible transcription"
contains "$(curl -s -X POST "http://127.0.0.1:$GATEWAY_PORT/v1/audio/transcriptions" -F "file=@$DATA/speech.wav" -F "response_format=srt")" '-->' "OpenAI transcription as SRT"
MEETING_STT=$(curl -s -X POST "$BASE/meetings/$MID/transcribe" -F "audio=@$DATA/speech.wav" -F "diarize=true")
contains "$MEETING_STT" '"segments"' "meeting transcription"
contains "$MEETING_STT" 'Speaker' "speaker labels assigned"

echo "captures"
contains "$(curl -s "$BASE/captures")" "$CID" "capture listed"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/captures/$CID/refine" "${JSON[@]}" -d '{"level":"dictation"}')" 200 "capture refined"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/captures/$CID/speak" "${JSON[@]}" -d '{}')" 202 "capture spoken"

echo "multi-sample voices"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/voices/$VID/samples" -F "sample=@$DATA/speech.wav")" 201 "voice sample added"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/voices/$VID/samples" -F "sample=@$DATA/speech.wav")" 201 "second voice sample added"
contains "$(curl -s "$BASE/voices/$VID/samples")" '"count":2' "samples listed"

echo "streaming transcription"
STREAM=$(curl -s -X POST "$BASE/meetings/$MID/stream" -F "audio=@$DATA/speech.wav" -F "language=en" -F "final=true")
contains "$STREAM" '"segments"' "streaming chunk accepted"
contains "$STREAM" '"final":true' "streaming session finalised"
contains "$(curl -s "$BASE/meetings/$MID/segments")" '"source":"live"' "live segment persisted"

echo "meeting chat"
CHAT=$(curl -s -X POST "$BASE/meetings/$MID/chat" "${JSON[@]}" -d '{"question":"When is the audit summary due?"}')
contains "$CHAT" 'Friday' "chat answers from the transcript"
contains "$CHAT" '"citations"' "chat returns citations"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/meetings/nope/chat" "${JSON[@]}" -d '{"question":"hi"}')" 404 "chat on a missing meeting is 404"

echo "stories"
STORY=$(curl -s -X POST "$BASE/stories" "${JSON[@]}" -d '{"title":"Smoke story","language":"en"}')
SID=$(printf '%s' "$STORY" | python3 -c 'import json,sys; print(json.load(sys.stdin)["story"]["id"])')
contains "$STORY" 'Smoke story' "story created"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/stories/$SID/clips" "${JSON[@]}" \
  -d "{\"track\":0,\"position_ms\":0,\"text\":\"The first line of the story.\",\"voice_id\":\"$VID\"}")" 201 "clip added"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/stories/$SID/clips" "${JSON[@]}" \
  -d "{\"track\":1,\"position_ms\":900,\"text\":\"The second line overlaps politely.\",\"voice_id\":\"$VID\"}")" 201 "second clip added"
contains "$(curl -s "$BASE/stories/$SID")" '"tracks":2' "story tracks reported"
RENDERED=$(curl -s -X POST "$BASE/stories/$SID/render" "${JSON[@]}" -d '{}')
contains "$RENDERED" '"status":"completed"' "story rendered"
curl -s -o "$DATA/story.wav" "$BASE/stories/$SID/audio"
check "$(head -c 4 "$DATA/story.wav")" "RIFF" "story audio is a WAV"
check "$(python3 -c 'import os,sys; print(1 if os.path.getsize(sys.argv[1]) > 1000 else 0)' "$DATA/story.wav")" 1 "story is a real mix"

echo "story exports"
check "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/stories/$SID/audio?format=exe")" 400 "unknown export format refused"
if command -v ffmpeg >/dev/null; then
  curl -s -o "$DATA/story.m4b" "$BASE/stories/$SID/audio?format=m4b"
  check "$(head -c 8 "$DATA/story.m4b" | tail -c 4)" "ftyp" "story exported as an M4B audiobook"
  curl -s -o "$DATA/story.mp3" "$BASE/stories/$SID/audio?format=mp3"
  check "$(python3 -c 'import sys; d=open(sys.argv[1],"rb").read(3); print("mp3" if d==b"ID3" or d[0]==0xFF else "bad")' "$DATA/story.mp3")" "mp3" "story exported as MP3"
fi

echo "models and offline mode"
contains "$(curl -s "$BASE/models")" '"kokoro-82m-int8"' "legacy model inventory"
contains "$(curl -s "$BASE/models")" '"disk"' "disk accounting"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/models/whisper-base/unload" "${JSON[@]}" -d '{}')" 200 "model unload"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/models/whisper-base/download" "${JSON[@]}" -d '{"url":"https://evil.example/x.bin"}')" 400 "custom download URLs refused"
HUB=$(curl -s "$BASE/hub/catalog?kind=llm")
contains "$HUB" '"qwen3-4b"' "hub catalogue lists local LLMs"
contains "$HUB" '"pinned":true' "hub entries are pinned"
contains "$(curl -s "$BASE/hub/catalog?q=hindi")" 'hi_IN-pratham-medium' "hub search finds Hindi voices"
contains "$(curl -s "$BASE/hub/system")" '"recommended_tier"' "machine check for setup"
contains "$(curl -s "$BASE/readiness")" '"capabilities"' "readiness report"
contains "$(curl -s -X POST "$BASE/hub/policy" "${JSON[@]}" -d '{"offline":true}')" '"offline":true' "offline mode on"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/hub/install" "${JSON[@]}" -d '{"id":"whisper-cpp-tiny-q5_1"}')" 403 "offline mode blocks downloads"
contains "$(curl -s -X POST "$BASE/hub/policy" "${JSON[@]}" -d '{"offline":false}')" '"offline":false' "offline mode off"
contains "$(curl -s "$BASE/audit")" 'network.offline' "offline switch is audited"

echo "calendar, actions, redaction"
STAMP=$(python3 -c 'import datetime; print((datetime.datetime.now(datetime.UTC)+datetime.timedelta(hours=3)).strftime("%Y%m%dT%H%M%SZ"))')
ICS=$(printf 'BEGIN:VCALENDAR\\r\\nBEGIN:VEVENT\\r\\nUID:smoke\\r\\nSUMMARY:Smoke sync\\r\\nDTSTART:%s\\r\\nDURATION:PT30M\\r\\nEND:VEVENT\\r\\nEND:VCALENDAR' "$STAMP")
contains "$(curl -s -X POST "$BASE/calendar/import" "${JSON[@]}" -d "{\"ics\":\"$ICS\"}")" '"imported":1' "calendar imported"
contains "$(curl -s "$BASE/calendar/upcoming")" 'Smoke sync' "upcoming meetings"
contains "$(curl -s "$BASE/actions")" '"actions"' "action tracker"
contains "$(curl -s "$BASE/presence")" '"apps"' "meeting-app detection"
REDACTED=$(curl -s -X POST "$BASE/redact" "${JSON[@]}" -d '{"text":"mail priya@example.com, card 4111 1111 1111 1111"}')
contains "$REDACTED" '[EMAIL]' "email redacted"
contains "$REDACTED" '[CARD]' "card redacted"
contains "$(curl -s "$BASE/meetings/$MID/export?format=md&redact=true")" '#' "redacted export"
contains "$(curl -s "$BASE/voice-design/starting-points")" '"narrator"' "voice design starting points"

echo "capture and dictation"
CAPTURE_JSON=$(printf '' | ./native/build/notevoice-audio --in-rate 16000 \
  --capture-cmd "tail -c +45 '$DATA/speech.wav'" --wav "$DATA/captured.wav" 2>/dev/null || true)
contains "$CAPTURE_JSON" '"stream_end"' "capture helper processed a PCM stream"
check "$(head -c 4 "$DATA/captured.wav" 2>/dev/null)" "RIFF" "capture helper wrote a WAV"
DICTATE=$(cargo run --quiet -p notevoice-cli -- --server "http://127.0.0.1:$GATEWAY_PORT" \
  dictate --seconds 1 --no-paste --command "cat '$DATA/speech.wav'; sleep 2" 2>/dev/null | tail -n 1 || true)
contains "$DICTATE" '.' "dictation daemon transcribed a clip"

echo "mcp"
TOOLS=$(curl -s -X POST "http://127.0.0.1:$GATEWAY_PORT/mcp" "${JSON[@]}" -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}')
contains "$TOOLS" 'notevoice_speak' "mcp tools listed"
contains "$TOOLS" 'notevoice_summarize' "mcp summary tool"
contains "$TOOLS" 'notevoice_redact' "mcp redaction tool"
contains "$TOOLS" 'notevoice_list_actions' "mcp action tool"
mcp_payload() {
  # Extracts a tool's JSON text content and checks a top-level key is present.
  python3 -c 'import json,sys
r = json.load(sys.stdin)
text = r["result"]["content"][0]["text"]
payload = json.loads(text)
print("ok" if payload.get(sys.argv[1]) else "bad")' "$1"
}

PROFILES=$(curl -s -X POST "http://127.0.0.1:$GATEWAY_PORT/mcp" "${JSON[@]}" -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"notevoice_list_profiles","arguments":{}}}')
check "$(printf '%s' "$PROFILES" | mcp_payload voices)" ok "mcp list profiles returns voices"
SEARCHED=$(curl -s -X POST "http://127.0.0.1:$GATEWAY_PORT/mcp" "${JSON[@]}" -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"notevoice_search_meetings","arguments":{"query":"audit"}}}')
check "$(printf '%s' "$SEARCHED" | mcp_payload hits)" ok "mcp search returns hits"
SPOKEN=$(curl -s -X POST "http://127.0.0.1:$GATEWAY_PORT/mcp" "${JSON[@]}" -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"notevoice_speak","arguments":{"text":"Agent speech from the MCP server."}}}')
check "$(printf '%s' "$SPOKEN" | mcp_payload audio_url)" ok "mcp speak returns audio"

echo "keys and audit"
KEY=$(curl -s -X POST "$BASE/keys" "${JSON[@]}" -d '{"name":"smoke","scopes":["read"]}')
contains "$KEY" '"secret"' "key created"
contains "$(curl -s "$BASE/keys")" '"smoke"' "key listed"
AUDIT=$(curl -s "$BASE/audit")
contains "$AUDIT" 'meeting.create' "audit records writes"
contains "$AUDIT" 'generation.create' "audit records generations"

echo "security"
check "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/does-not-exist")" 404 "unknown API path is 404"
contains "$(curl -s "$BASE/does-not-exist")" 'unknown API endpoint' "unknown API path answers JSON"
contains "$(curl -s -D - -o /dev/null "http://127.0.0.1:$GATEWAY_PORT/healthz")" 'x-content-type-options: nosniff' "security headers present"
contains "$(curl -s "http://127.0.0.1:$GATEWAY_PORT/healthz")" '"database":{"ok":true}' "health checks the database"
contains "$(curl -s -D - -o /dev/null "http://127.0.0.1:$GATEWAY_PORT/")" "content-security-policy" "console sends a content policy"
SECRET=$(printf '%s' "$KEY" | jsonfield secret)
check "$(curl -s -o /dev/null -w '%{http_code}' -H 'authorization: Bearer nv_not_a_real_key' "$BASE/stats")" 401 "invalid key rejected"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/meetings?token=$SECRET" "${JSON[@]}" -d '{"title":"nope"}')" 401 "query keys are read-only"
check "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/meetings" -H "authorization: Bearer $SECRET" "${JSON[@]}" -d '{"title":"nope"}')" 403 "read-scoped key cannot write"
if curl -s -D - -o /dev/null -H 'Origin: https://localhost.evil.example' "$BASE/stats" | grep -qi 'access-control-allow-origin'; then
  echo "  FAIL lookalike origin rejected"
  fail=$((fail + 1))
else
  echo "  ok   lookalike origin rejected"
  pass=$((pass + 1))
fi
contains "$(curl -s -D - -o /dev/null -H 'Origin: http://localhost:3000' "$BASE/stats")" 'access-control-allow-origin: http://localhost:3000' "loopback origin allowed"
python3 -c 'import json; print(json.dumps({"values":{"k":"v"*9000}}))' > "$DATA/big-setting.json"
check "$(curl -s -o /dev/null -w '%{http_code}' -X PATCH "$BASE/settings" "${JSON[@]}" --data-binary @"$DATA/big-setting.json")" 400 "oversized setting rejected"
contains "$(seq 1 20 | xargs -P 8 -I{} curl -s -o /dev/null -w '%{http_code}\n' "$BASE/stats" | sort -u)" '200' "20 parallel reads stay healthy"
check "$(seq 1 20 | xargs -P 8 -I{} curl -s -o /dev/null -w '%{http_code}\n' "$BASE/stats" | sort -u | wc -l)" 1 "every parallel read succeeded"

echo "operations"
contains "$(curl -s -D - -o /dev/null "$BASE/stats")" 'x-request-id:' "responses carry a request id"
contains "$(curl -s -D - -o /dev/null -H 'x-request-id: smoke-request-1' "$BASE/stats")" 'x-request-id: smoke-request-1' "client request id is echoed"
contains "$(curl -s -D - -o /dev/null "$BASE/stats")" 'x-response-time-ms:' "responses carry a timing header"
METRICS=$(curl -s "$BASE/metrics")
contains "$METRICS" 'notevoice_uptime_seconds' "prometheus metrics exposed"
contains "$METRICS" 'notevoice_requests_total' "request counter exported"
contains "$METRICS" 'notevoice_responses_total{status="2xx"}' "status classes exported"
contains "$METRICS" 'notevoice_meetings' "storage gauges exported"
contains "$(curl -s -D - -o /dev/null "$BASE/metrics")" 'text/plain; version=0.0.4' "metrics use the prometheus content type"
check "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$GATEWAY_PORT/readyz")" 200 "readyz probe answers"
contains "$(curl -s "http://127.0.0.1:$GATEWAY_PORT/readyz")" '"draining":false' "readyz reports not draining"
contains "$(curl -s "http://127.0.0.1:$GATEWAY_PORT/healthz")" '"schema_version":3' "health reports the schema version"
contains "$(curl -s "$BASE/system/info")" '"request_timeout_secs":600' "system info reports the request budget"

if python3 scripts/backup.py --data "$DATA" --out "$DATA/backup.tar.gz" >/dev/null 2>&1 \
  && python3 scripts/backup.py --verify "$DATA/backup.tar.gz" >/dev/null 2>&1; then
  echo "  ok   backup created and verified"
  pass=$((pass + 1))
else
  echo "  FAIL backup created and verified"
  fail=$((fail + 1))
fi

if python3 scripts/backup.py --data "$DATA" --out "$DATA/tampered.tar.gz" >/dev/null 2>&1; then
  python3 - "$DATA/tampered.tar.gz" <<'PY'
import sys, tarfile
# Rebuild the archive with a corrupted database but the original manifest.
path = sys.argv[1]
with tarfile.open(path, "r:gz") as source:
    members = {m.name: source.extractfile(m).read() for m in source.getmembers() if m.isfile()}
members["notevoice.db"] = b"not a database"
with tarfile.open(path, "w:gz") as target:
    import io
    for name, payload in members.items():
        info = tarfile.TarInfo(name)
        info.size = len(payload)
        target.addfile(info, io.BytesIO(payload))
PY
  if python3 scripts/backup.py --verify "$DATA/tampered.tar.gz" >/dev/null 2>&1; then
    echo "  FAIL corrupted backup rejected"
    fail=$((fail + 1))
  else
    echo "  ok   corrupted backup rejected"
    pass=$((pass + 1))
  fi
fi

echo "cli"
contains "$(cargo run --quiet -p notevoice-cli -- --server "http://127.0.0.1:$GATEWAY_PORT" doctor 2>&1 || true)" 'gateway: ok' "cli doctor"

echo
echo "smoke: $pass passed, $fail failed"
[[ "$fail" -eq 0 ]] || exit 1
echo "SMOKE OK"
