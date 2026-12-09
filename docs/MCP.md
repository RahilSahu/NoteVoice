# MCP server

NoteVoice.ai ships a Model Context Protocol server at `POST /mcp` (JSON-RPC 2.0
over HTTP). Any MCP-aware agent — Claude Code, Cursor, Cline, VS Code — can
speak, transcribe, search meetings and generate summaries through your own
infrastructure.

Protocol version: `2024-11-05`. Methods: `initialize`,
`notifications/initialized`, `ping`, `tools/list`, `tools/call`.

## Connect a client

Claude Code:

```bash
claude mcp add notevoice \
  --transport http \
  --url http://127.0.0.1:17493/mcp
```

With authentication enabled:

```bash
claude mcp add notevoice \
  --transport http \
  --url http://127.0.0.1:17493/mcp \
  --header "Authorization: Bearer $NOTEVOICE_API_KEY"
```

Generic JSON config:

```json
{
  "mcpServers": {
    "notevoice": {
      "type": "http",
      "url": "http://127.0.0.1:17493/mcp",
      "headers": { "Authorization": "Bearer nv_your_key" }
    }
  }
}
```

## Tools

| Tool | Arguments | Returns |
| --- | --- | --- |
| `notevoice_speak` | `text`, `voice_id?`, `persona?`, `engine?` | generation id, duration, `audio_url` |
| `notevoice_transcribe` | `audio_base64`, `model?`, `language?` | capture id, transcript |
| `notevoice_list_captures` | `limit?` | recent transcripts |
| `notevoice_list_profiles` | — | voices with language/engine/persona |
| `notevoice_search_meetings` | `query` | matching meetings and lines with snippets |
| `notevoice_summarize` | `meeting_id`, `template?` | Markdown summary + action items |
| `notevoice_get_transcript` | `meeting_id` | speaker-labelled timestamped transcript |
| `notevoice_list_actions` | `status?` (`open`, `done`, `dropped`, `all`) | action items across meetings |
| `notevoice_upcoming_meetings` | `days?` | imported calendar events |
| `notevoice_redact` | `text`, `kinds?` | text with PII/secrets replaced + report |
| `notevoice_readiness` | — | what works now and what to install |
| `notevoice_list_models` | — | installed models and offline mode |
| `notevoice_dub_status` | — | dubbing projects and progress |

On a server with per-user isolation, every tool sees only the calling key's
data. `notevoice_speak` reads Markdown as plain words.

`notevoice_speak` waits up to 180 s for local synthesis. Longer jobs return
`status: "queued"` plus an `audio_url` to poll.

## Examples

List tools:

```bash
curl -s localhost:17493/mcp -H 'content-type: application/json' -d '{
  "jsonrpc":"2.0","id":1,"method":"tools/list","params":{}
}' | jq '.result.tools[].name'
```

Speak:

```bash
curl -s localhost:17493/mcp -H 'content-type: application/json' -d '{
  "jsonrpc":"2.0","id":2,"method":"tools/call",
  "params":{"name":"notevoice_speak","arguments":{"text":"Build is green."}}
}' | jq -r '.result.content[0].text'
```

Summarise:

```bash
curl -s localhost:17493/mcp -H 'content-type: application/json' -d '{
  "jsonrpc":"2.0","id":3,"method":"tools/call",
  "params":{"name":"notevoice_summarize","arguments":{"meeting_id":"'$ID'","template":"standup"}}
}' | jq -r '.result.content[0].text'
```

## Behaviour notes

- Every call is authenticated and scoped like the REST API; agent writes are
  recorded in the audit log (`mcp.speak`, `mcp.summarize`).
- Results are returned as a single `text` content item containing pretty JSON,
  which keeps them readable for every client.
- Nothing is sent to a third party; the agent talks to your gateway only.
- Errors use JSON-RPC codes: `-32601` unknown method, `-32602` bad arguments or
  missing entity, `-32603` internal/engine failure, `-32000` generation failed.
