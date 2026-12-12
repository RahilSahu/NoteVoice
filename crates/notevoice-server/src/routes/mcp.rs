//! Built-in Model Context Protocol server (Streamable HTTP, JSON-RPC 2.0).
//!
//! Any MCP-aware agent (Claude Code, Cursor, Cline, VS Code) can speak,
//! transcribe, search and summarise through the same local, private stack.

use std::time::Duration;

use axum::extract::State;
use axum::{Extension, Json};
use serde_json::{json, Value};

use notevoice_core::base64;
use notevoice_core::engine::SummaryRequest;
use notevoice_core::models::{ActionItem, Effect, NewGeneration};

use crate::auth::{Actor, Caller};
use crate::routes::timestamp;
use crate::state::AppState;
use notevoice_core::db::Owned;

const PROTOCOL_VERSION: &str = "2024-11-05";

pub async fn handle(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Extension(caller): Extension<Caller>,
    Json(request): Json<Value>,
) -> Json<Value> {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = request.get("params").cloned().unwrap_or(Value::Null);

    let outcome: Result<Value, (i64, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "serverInfo": { "name": "notevoice", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": { "tools": { "listChanged": false } },
            "instructions": "Private, on-device meeting and voice tools. Nothing leaves this host."
        })),
        "notifications/initialized" | "initialized" => Ok(Value::Null),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => call_tool(&state, &actor, &caller, &params).await,
        other => Err((-32601, format!("method not found: {other}"))),
    };

    match outcome {
        Ok(result) => Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        Err((code, message)) => Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        })),
    }
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "notevoice_speak",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
            "description": "Synthesise speech with a local voice profile and return the generation id. Audio never leaves the host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Text to speak" },
                    "voice_id": { "type": "string", "description": "Voice profile id (omit for the default engine voice)" },
                    "persona": { "type": "boolean", "description": "Rewrite the text in the voice's persona first" },
                    "engine": { "type": "string", "description": "TTS engine override, e.g. kokoro, chatterbox, piper" }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "notevoice_transcribe",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false },
            "description": "Transcribe base64 audio with the local whisper engine and store it as a capture.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "audio_base64": { "type": "string" },
                    "model": { "type": "string" },
                    "language": { "type": "string" }
                },
                "required": ["audio_base64"]
            }
        }),
        json!({
            "name": "notevoice_list_captures",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "List recent dictation captures (transcripts).",
            "inputSchema": {
                "type": "object",
                "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 200 } }
            }
        }),
        json!({
            "name": "notevoice_list_profiles",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "List available voice profiles and their languages.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "notevoice_search_meetings",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Full-text search across meeting titles, notes and transcripts.",
            "inputSchema": {
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"]
            }
        }),
        json!({
            "name": "notevoice_summarize",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": true },
            "description": "Generate (or regenerate) a meeting summary and action items with the local model.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "meeting_id": { "type": "string" },
                    "template": { "type": "string", "enum": ["standard", "standup", "client-call", "interview", "retro", "one-on-one"] }
                },
                "required": ["meeting_id"]
            }
        }),
        json!({
            "name": "notevoice_list_actions",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Open (or all) action items across every meeting, with owner, due date and meeting.",
            "inputSchema": {
                "type": "object",
                "properties": { "status": { "type": "string", "enum": ["open", "done", "all"] } }
            }
        }),
        json!({
            "name": "notevoice_upcoming_meetings",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Upcoming meetings from the locally imported calendar (.ics), next N days.",
            "inputSchema": {
                "type": "object",
                "properties": { "days": { "type": "integer", "minimum": 1, "maximum": 60 } }
            }
        }),
        json!({
            "name": "notevoice_redact",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Replace personal data and secrets (emails, phones, cards, IDs, keys, tokens) in text with placeholders. Local, deterministic.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "kinds": { "type": "array", "items": { "type": "string" }, "description": "Subset of kinds; all when omitted" }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "notevoice_readiness",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Whether speech, transcription, dictation and writing help can run, and which model fixes each.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "notevoice_list_models",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Installed local models (speech, transcription, LLM) and whether offline mode is on.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "notevoice_dub_status",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Dubbing projects with their progress (lines translated, voiced, needing fixes, exports).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "notevoice_get_transcript",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            "description": "Return the full timestamped transcript of a meeting.",
            "inputSchema": {
                "type": "object",
                "properties": { "meeting_id": { "type": "string" } },
                "required": ["meeting_id"]
            }
        }),
    ]
}

async fn call_tool(
    state: &AppState,
    actor: &Actor,
    caller: &Caller,
    params: &Value,
) -> Result<Value, (i64, String)> {
    let mine = caller.filter(state);
    // Another user's meeting answers exactly like a missing one.
    let check_meeting = |id: &str| -> Result<(), (i64, String)> {
        if let Some(mine) = mine {
            if let Some(owner) = state.db.owner_of(Owned::Meeting, id).map_err(internal)? {
                if owner != mine {
                    return Err((-32602, "meeting not found".to_string()));
                }
            }
        }
        Ok(())
    };
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "missing tool name".to_string()))?;
    let args = params.get("arguments").cloned().unwrap_or(json!({}));

    match name {
        "notevoice_list_profiles" => {
            let voices = state.db.list_voices(mine).map_err(internal)?;
            Ok(text_result(&json!({
                "voices": voices.iter().map(|v| json!({
                    "id": v.id,
                    "name": v.name,
                    "language": v.language,
                    "engine": v.engine,
                    "is_preset": v.is_preset,
                    "persona": v.persona,
                })).collect::<Vec<_>>()
            })))
        }
        "notevoice_list_captures" => {
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(20);
            let captures = state.db.list_captures(limit, mine).map_err(internal)?;
            Ok(text_result(&json!({
                "captures": captures.iter().map(|c| json!({
                    "id": c.id,
                    "transcript": c.transcript,
                    "refined": c.refined,
                    "created_at": c.created_at,
                })).collect::<Vec<_>>()
            })))
        }
        "notevoice_list_actions" => {
            let status = args
                .get("status")
                .and_then(Value::as_str)
                .filter(|s| *s != "all");
            let actions = state.db.list_actions(status, 500, mine).map_err(internal)?;
            Ok(text_result(&json!({ "actions": actions })))
        }
        "notevoice_upcoming_meetings" => {
            let days = args
                .get("days")
                .and_then(Value::as_i64)
                .unwrap_or(7)
                .clamp(1, 60);
            let now = chrono::Utc::now();
            let events = state
                .db
                .calendar_between(
                    &now.to_rfc3339(),
                    &(now + chrono::Duration::days(days)).to_rfc3339(),
                    100,
                    mine,
                )
                .map_err(internal)?;
            Ok(text_result(&json!({ "events": events })))
        }
        "notevoice_redact" => {
            let text = arg_str(&args, "text")?;
            let mut kinds = Vec::new();
            for name in args
                .get("kinds")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let name = name.as_str().unwrap_or("");
                kinds.push(
                    notevoice_core::redact::Kind::parse(name)
                        .ok_or((-32602, format!("unknown redaction kind '{name}'")))?,
                );
            }
            let (clean, report) = notevoice_core::redact::redact(&text, &kinds);
            Ok(text_result(&json!({ "text": clean, "report": report })))
        }
        "notevoice_readiness" | "notevoice_list_models" | "notevoice_dub_status" => {
            let path = match name {
                "notevoice_readiness" => "/readiness",
                "notevoice_list_models" => "/hub/catalog?installed=true",
                _ => "/dub/projects",
            };
            let reply = state
                .engine
                .call_json(reqwest::Method::GET, path, None)
                .await
                .map_err(|error| (-32000, format!("engine unreachable: {error}")))?;
            let mut body = reply.body;
            if name == "notevoice_list_models" {
                let models: Vec<Value> = body
                    .get("models")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| json!({ "id": m["id"], "name": m["name"], "kind": m["kind"], "license": m["license"], "state": m["state"] }))
                    .collect();
                body = json!({ "models": models, "policy": body.get("policy").cloned().unwrap_or(Value::Null) });
            }
            if name == "notevoice_dub_status" {
                if let Some(mine) = mine {
                    let allowed = state.db.dub_projects_for(mine).map_err(internal)?;
                    if let Some(projects) = body.get_mut("projects").and_then(Value::as_array_mut) {
                        projects.retain(|p| {
                            p["id"]
                                .as_str()
                                .is_some_and(|id| allowed.iter().any(|a| a == id))
                        });
                    }
                }
            }
            Ok(text_result(&body))
        }
        "notevoice_search_meetings" => {
            let query = arg_str(&args, "query")?;
            let hits = state.db.search(&query, 25, mine).map_err(internal)?;
            Ok(text_result(&json!({ "hits": hits })))
        }
        "notevoice_get_transcript" => {
            let meeting_id = arg_str(&args, "meeting_id")?;
            check_meeting(&meeting_id)?;
            let meeting = state
                .db
                .get_meeting(&meeting_id)
                .map_err(internal)?
                .ok_or((-32602, "meeting not found".to_string()))?;
            let segments = state.db.list_segments(&meeting_id).map_err(internal)?;
            let transcript = segments
                .iter()
                .map(|s| format!("[{}] {}: {}", timestamp(s.start_ms), s.speaker, s.text))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(text_result(&json!({
                "meeting_id": meeting_id,
                "title": meeting.title,
                "duration_ms": meeting.duration_ms,
                "transcript": transcript,
            })))
        }
        "notevoice_summarize" => {
            let meeting_id = arg_str(&args, "meeting_id")?;
            check_meeting(&meeting_id)?;
            let template = args
                .get("template")
                .and_then(Value::as_str)
                .unwrap_or("standard")
                .to_string();
            let meeting = state
                .db
                .get_meeting(&meeting_id)
                .map_err(internal)?
                .ok_or((-32602, "meeting not found".to_string()))?;
            let segments = state.db.list_segments(&meeting_id).map_err(internal)?;
            if segments.is_empty() {
                return Err((-32602, "meeting has no transcript".to_string()));
            }
            let transcript = segments
                .iter()
                .map(|s| format!("[{}] {}: {}", timestamp(s.start_ms), s.speaker, s.text))
                .collect::<Vec<_>>()
                .join("\n");
            let choice = crate::llm_settings::resolve(state, None, None);
            let response = state
                .engine
                .summarize(&SummaryRequest {
                    transcript,
                    template: template.clone(),
                    provider: choice.provider,
                    model: choice.model,
                    title: meeting.title,
                    language: meeting.language,
                    custom_prompt: String::new(),
                    api_key: choice.api_key,
                    base_url: choice.base_url,
                })
                .await
                .map_err(internal)?;
            let actions: Vec<ActionItem> = response.actions.clone();
            let summary = state
                .db
                .add_summary(
                    &meeting_id,
                    &template,
                    &response.provider,
                    &response.model,
                    &response.content_md,
                    &actions,
                )
                .map_err(internal)?;
            state
                .db
                .add_audit(&actor.0, "mcp.summarize", &meeting_id, &template)
                .ok();
            Ok(text_result(&json!({
                "summary_id": summary.id,
                "content_md": summary.content_md,
                "actions": summary.actions,
                "provider": summary.provider,
                "model": summary.model,
            })))
        }
        "notevoice_transcribe" => {
            let encoded = arg_str(&args, "audio_base64")?;
            let bytes = base64::decode(&encoded).map_err(|e| (-32602, e))?;
            let model = args
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or(&state.settings.default_stt_model)
                .to_string();
            let language = args
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or("auto");
            let result = state
                .engine
                .transcribe(bytes, "mcp.wav", &model, language, false)
                .await
                .map_err(internal)?;
            let capture = state
                .db
                .create_capture(
                    &result.text,
                    None,
                    result.duration_ms,
                    &result.model,
                    &result.language,
                )
                .map_err(internal)?;
            state
                .db
                .set_owner(Owned::Capture, &capture.id, &caller.owner)
                .map_err(internal)?;
            Ok(text_result(&json!({
                "capture_id": capture.id,
                "text": capture.transcript,
                "model": capture.stt_model,
                "duration_ms": capture.duration_ms,
            })))
        }
        "notevoice_speak" => {
            let text = notevoice_core::speakable::speakable(&arg_str(&args, "text")?);
            let voice_id = args
                .get("voice_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let engine = args
                .get("engine")
                .and_then(Value::as_str)
                .map(str::to_string);
            let persona = args
                .get("persona")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            crate::auth::ensure_voice_visible(state, caller, voice_id.as_deref())
                .map_err(|_| (-32602, "voice not found".to_string()))?;
            if voice_id.is_some() {
                let _ = state
                    .db
                    .get_voice(voice_id.as_deref().unwrap_or_default())
                    .map_err(internal)?
                    .ok_or((-32602, "voice not found".to_string()))?;
            }
            let payload = NewGeneration {
                text,
                voice_id: voice_id.clone(),
                engine,
                effects: Vec::<Effect>::new(),
                version_of: None,
                take: None,
                seed: None,
                persona,
            };
            let generation = state
                .db
                .create_generation(&payload, &state.settings.default_tts_engine)
                .map_err(internal)?;
            state
                .db
                .set_owner(Owned::Generation, &generation.id, &caller.owner)
                .map_err(internal)?;
            state
                .queue
                .enqueue(&generation.id)
                .await
                .map_err(internal)?;
            state
                .db
                .add_audit(&actor.0, "mcp.speak", &generation.id, "agent request")
                .ok();

            // Wait briefly so an agent gets a playable result in one turn.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Ok(Some(current)) = state.db.get_generation(&generation.id) {
                    match current.status.as_str() {
                        "completed" => {
                            return Ok(text_result(&json!({
                                "generation_id": current.id,
                                "status": current.status,
                                "duration_ms": current.duration_ms,
                                "sample_rate": current.sample_rate,
                                "audio_url": format!("/api/v1/generations/{}/audio", current.id),
                                "voice_id": voice_id,
                            })))
                        }
                        "failed" => {
                            return Err((
                                -32000,
                                current.error.unwrap_or_else(|| "generation failed".into()),
                            ))
                        }
                        _ => {}
                    }
                }
                if tokio::time::Instant::now() > deadline {
                    return Ok(text_result(&json!({
                        "generation_id": generation.id,
                        "status": "queued",
                        "audio_url": format!("/api/v1/generations/{}/audio", generation.id),
                        "note": "still synthesising; poll the generation id",
                    })));
                }
            }
        }
        other => Err((-32602, format!("unknown tool: {other}"))),
    }
}

fn arg_str(args: &Value, key: &str) -> Result<String, (i64, String)> {
    args.get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
        .ok_or((-32602, format!("argument '{key}' is required")))
}

fn text_result(value: &Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": serde_json::to_string_pretty(value).unwrap_or_default() }],
        "isError": false,
    })
}

fn internal(error: impl std::fmt::Display) -> (i64, String) {
    (-32603, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::tool_definitions;

    #[test]
    fn every_tool_carries_all_four_annotation_hints() {
        let tools = tool_definitions();
        assert_eq!(tools.len(), 13);
        for tool in &tools {
            let annotations = tool
                .get("annotations")
                .unwrap_or_else(|| panic!("{} has no annotations", tool["name"]));
            for hint in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    annotations[hint].is_boolean(),
                    "{} missing boolean {hint}",
                    tool["name"]
                );
            }
        }
        let by_name = |name: &str| {
            tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap()["annotations"]
                .clone()
        };
        assert_eq!(by_name("notevoice_list_profiles")["readOnlyHint"], true);
        assert_eq!(by_name("notevoice_speak")["readOnlyHint"], false);
        assert_eq!(by_name("notevoice_summarize")["openWorldHint"], true);
    }
}
