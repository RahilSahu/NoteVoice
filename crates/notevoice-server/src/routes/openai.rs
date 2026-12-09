//! OpenAI-compatible TTS surface (Voicebox 0.7 parity), mounted at `/v1`
//! alongside — not under — the native `/api/v1` API.
//!
//! `POST /v1/audio/speech` and `GET /v1/models` reuse the existing
//! generation queue, engine client and model inventory; no synthesis logic
//! is duplicated here. The router is layered with the same auth guard as
//! `/api/v1` in `build_app`, so `NOTEVOICE_REQUIRE_AUTH=true` protects this
//! surface exactly the same way (loopback trust otherwise).

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use notevoice_core::models::NewGeneration;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::routes::binary_response;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/audio/speech", post(create_speech))
        .route("/audio/transcriptions", post(create_transcription))
        .route("/audio/translations", post(create_translation))
        .route("/models", get(list_models))
        .route("/audio/voices", get(list_voices))
}

/// OpenAI's response formats. WAV and PCM are native; the rest are encoded
/// with the local ffmpeg (`notevoice_core::transcode`). Unknown formats are a
/// 400 naming what is supported — never WAV bytes mislabelled as another type.
pub const SUPPORTED_FORMATS: &[&str] = &["wav", "mp3", "opus", "aac", "flac", "pcm"];

const MAX_TTS_CHARS: usize = 50_000;
const SPEECH_WAIT: Duration = Duration::from_secs(120);
const SPEECH_POLL: Duration = Duration::from_millis(100);

#[derive(Deserialize)]
pub struct SpeechRequest {
    /// OpenAI model name. `tts-1` / `tts-1-hd` map to the configured default
    /// engine; any other value is taken as a NoteVoice engine name
    /// (e.g. `kokoro`). Omitted means the default engine.
    #[serde(default)]
    pub model: Option<String>,
    /// The text to synthesise (OpenAI's `input`).
    #[serde(default)]
    pub input: Option<String>,
    /// A voice profile id, a preset/profile name, a Kokoro voice id
    /// (e.g. `af_heart`), or an OpenAI built-in voice name
    /// (alloy/echo/fable/onyx/nova/shimmer).
    #[serde(default)]
    pub voice: Option<String>,
    /// wav (default), mp3, opus, aac, flac or pcm (see `SUPPORTED_FORMATS`).
    #[serde(default)]
    pub response_format: Option<String>,
}

/// Maps an OpenAI built-in voice name onto the Kokoro preset that stands in
/// for it, so stock OpenAI clients work unchanged.
fn openai_voice_alias(voice: &str) -> Option<&'static str> {
    match voice {
        "alloy" => Some("af_alloy"),
        "echo" => Some("am_echo"),
        "fable" => Some("bm_fable"),
        "onyx" => Some("am_onyx"),
        "nova" => Some("af_nova"),
        "shimmer" => Some("af_bella"),
        _ => None,
    }
}

/// Resolves the `voice` field to a stored voice profile id, if it names
/// one. Unknown voices are a validation error, not a silent default.
fn resolve_voice_id(
    state: &AppState,
    caller: &Caller,
    voice: Option<&str>,
) -> ApiResult<Option<String>> {
    let Some(voice) = voice.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if let Some(found) = state.db.get_voice(voice)? {
        crate::auth::ensure_voice_visible(state, caller, Some(&found.id))?;
        return Ok(Some(found.id));
    }
    let wanted = openai_voice_alias(voice).unwrap_or(voice);
    let by_name = state
        .db
        .list_voices(caller.filter(state))?
        .into_iter()
        .find(|candidate| candidate.name.eq_ignore_ascii_case(wanted));
    match by_name {
        Some(found) => Ok(Some(found.id)),
        None => Err(ApiError::bad_request(format!(
            "unknown voice '{voice}': pass a voice profile id, a preset name, \
             a Kokoro voice id (e.g. af_heart) or an OpenAI voice name"
        ))),
    }
}

/// Finds `voice` among the built-in voices of the installed engines (the one
/// named by `model` first) and returns its shared preset row and engine.
async fn engine_voice(
    state: &AppState,
    voice: &str,
    model: Option<&str>,
) -> Option<(notevoice_core::models::Voice, String)> {
    if voice.is_empty() || voice.len() > 128 {
        return None;
    }
    let catalog = state.engine.engines().await.ok()?;
    let engines = catalog.get("tts")?.as_array()?;
    let preferred = model
        .map(str::trim)
        .filter(|m| !m.is_empty() && !matches!(*m, "tts-1" | "tts-1-hd"));
    let mut ordered: Vec<&Value> = engines.iter().collect();
    ordered.sort_by_key(|e| preferred.is_none_or(|p| e["name"].as_str() != Some(p)));
    for entry in ordered {
        let id = entry["name"].as_str().unwrap_or_default();
        if id.is_empty() || id == "mock" || entry["available"] == Value::Bool(false) {
            continue;
        }
        let has = entry["voices"]
            .as_array()
            .is_some_and(|voices| voices.iter().any(|v| v.as_str() == Some(voice)));
        if has {
            let row = state.db.ensure_engine_voice(voice, id).ok()?;
            return Some((row, id.to_string()));
        }
    }
    None
}

fn resolve_engine(state: &AppState, model: Option<&str>) -> String {
    match model.map(str::trim).filter(|value| !value.is_empty()) {
        None | Some("tts-1") | Some("tts-1-hd") => state.settings.default_tts_engine.clone(),
        Some(name) => name.to_string(),
    }
}

/// Validates the OpenAI speech request without touching the queue. Split
/// out so the validation rules are unit-testable and run before any work
/// is enqueued.
pub fn validate_speech(request: &SpeechRequest) -> ApiResult<(String, String)> {
    let input = request
        .input
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("input is required"))?;
    if input.chars().count() > MAX_TTS_CHARS {
        return Err(ApiError::bad_request(format!(
            "input exceeds the {MAX_TTS_CHARS} character limit"
        )));
    }
    let format = request
        .response_format
        .as_deref()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "wav".to_string());
    if !SUPPORTED_FORMATS.contains(&format.as_str()) {
        return Err(ApiError::bad_request(format!(
            "unsupported response_format '{format}': supported formats are: {}",
            SUPPORTED_FORMATS.join(", ")
        )));
    }
    Ok((input.to_string(), format))
}

async fn create_speech(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Extension(caller): Extension<Caller>,
    Json(request): Json<SpeechRequest>,
) -> ApiResult<axum::response::Response> {
    let (input, format_name) = validate_speech(&request)?;
    let format = notevoice_core::transcode::Format::parse(&format_name)
        .unwrap_or(notevoice_core::transcode::Format::Wav);
    if format.needs_ffmpeg() && !notevoice_core::transcode::available() {
        return Err(ApiError::bad_request(format!(
            "response_format '{format_name}' needs ffmpeg on the NoteVoice host; use wav or pcm, or install ffmpeg"
        )));
    }
    let mut engine = resolve_engine(&state, request.model.as_deref());
    let voice_id = match resolve_voice_id(&state, &caller, request.voice.as_deref()) {
        Ok(id) => id,
        Err(not_a_profile) => {
            // Not a saved profile: maybe a built-in voice of an installed
            // engine (Piper's en_US-lessac-medium, any Kokoro id, …).
            let wanted = request.voice.as_deref().unwrap_or_default().trim();
            match engine_voice(&state, wanted, request.model.as_deref()).await {
                Some((voice, voice_engine)) => {
                    engine = voice_engine;
                    Some(voice.id)
                }
                None => return Err(not_a_profile),
            }
        }
    };

    // Reuse the native generation path verbatim: same row, same queue,
    // same engine client, same on-disk WAV the /api/v1 routes serve.
    let payload = NewGeneration {
        text: notevoice_core::speakable::speakable(&input),
        voice_id,
        engine: Some(engine),
        effects: Vec::new(),
        version_of: None,
        take: None,
        seed: None,
        persona: false,
    };
    let generation = state
        .db
        .create_generation(&payload, &state.settings.default_tts_engine)?;
    state.db.set_owner(
        notevoice_core::db::Owned::Generation,
        &generation.id,
        &caller.owner,
    )?;
    state
        .queue
        .enqueue(&generation.id)
        .await
        .map_err(ApiError::from)?;
    state.db.add_audit(
        &actor.0,
        "generation.create",
        &generation.id,
        "via OpenAI-compatible /v1/audio/speech",
    )?;

    // The OpenAI API is synchronous, so wait (bounded) for the queued job
    // to reach a terminal state, then stream the stored audio back.
    let deadline = tokio::time::Instant::now() + SPEECH_WAIT;
    loop {
        let current = state
            .db
            .get_generation(&generation.id)?
            .ok_or_else(|| ApiError::not_found("generation"))?;
        match current.status.as_str() {
            "completed" => {
                let path = current
                    .audio_path
                    .ok_or_else(|| ApiError::not_found("audio"))?;
                let bytes = std::fs::read(&path).map_err(|_| ApiError::not_found("audio file"))?;
                let encoded =
                    notevoice_core::transcode::transcode(bytes, format, &Default::default())
                        .await
                        .map_err(|error| {
                            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
                        })?;
                return Ok(binary_response(
                    encoded,
                    format.content_type(),
                    &format!("speech.{}", format.extension()),
                ));
            }
            "failed" => {
                return Err(ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    format!(
                        "generation failed: {}",
                        current.error.unwrap_or_else(|| "engine error".into())
                    ),
                ));
            }
            _ => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(ApiError::new(
                        StatusCode::GATEWAY_TIMEOUT,
                        "generation did not complete in time; it is still queued \
                         and can be fetched from /api/v1/generations",
                    ));
                }
                tokio::time::sleep(SPEECH_POLL).await;
            }
        }
    }
}

/// OpenAI `model` names map to local STT models; anything else passes through.
fn stt_model(state: &AppState, model: Option<&String>) -> String {
    match model.map(|m| m.trim()).unwrap_or("") {
        "" | "whisper-1" | "gpt-4o-transcribe" | "gpt-4o-mini-transcribe" => {
            state.settings.default_stt_model.clone()
        }
        other => other.to_string(),
    }
}

/// `POST /v1/audio/transcriptions` — multipart `file`, `model`, `language`,
/// `response_format` (json, text, srt, vtt, verbose_json) and
/// `timestamp_granularities[]` (segment, word). Any container ffmpeg can read
/// is accepted; audio never leaves the host.
async fn create_transcription(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    multipart: axum::extract::Multipart,
) -> ApiResult<axum::response::Response> {
    transcription_inner(state, actor, multipart, false).await
}

/// `POST /v1/audio/translations` — like transcriptions, but the text is
/// translated to English by the configured local LLM.
async fn create_translation(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    multipart: axum::extract::Multipart,
) -> ApiResult<axum::response::Response> {
    transcription_inner(state, actor, multipart, true).await
}

async fn transcription_inner(
    state: AppState,
    actor: Actor,
    mut multipart: axum::extract::Multipart,
    translate: bool,
) -> ApiResult<axum::response::Response> {
    use axum::response::IntoResponse;
    use notevoice_core::models::TimedText;
    use notevoice_core::subtitles;

    let limit = state.settings.max_upload_mb * 1024 * 1024;
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut fields: std::collections::HashMap<String, String> = Default::default();
    let mut words = false;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("multipart: {error}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        let filename = field.file_name().map(str::to_string);
        let data = field
            .bytes()
            .await
            .map_err(|error| ApiError::bad_request(format!("upload: {error}")))?;
        if data.len() > limit {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "upload exceeds the size limit",
            ));
        }
        if name == "file" || filename.is_some() {
            file = Some((filename.unwrap_or_else(|| "audio".into()), data.to_vec()));
        } else if name.starts_with("timestamp_granularities") {
            words |= String::from_utf8_lossy(&data).trim() == "word";
        } else {
            fields.insert(name, String::from_utf8_lossy(&data).trim().to_string());
        }
    }
    let (filename, bytes) = file.ok_or_else(|| ApiError::bad_request("file is required"))?;
    let format = fields
        .get("response_format")
        .cloned()
        .unwrap_or_else(|| "json".into());
    if !matches!(
        format.as_str(),
        "json" | "text" | "srt" | "vtt" | "verbose_json"
    ) {
        return Err(ApiError::bad_request(format!(
            "unsupported response_format '{format}': json, text, srt, vtt or verbose_json"
        )));
    }
    let wav = notevoice_core::transcode::decode_to_wav(bytes)
        .await
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    let options = notevoice_core::engine::SttOptions {
        engine: String::new(),
        timestamps: if words {
            "words".into()
        } else {
            "segments".into()
        },
        speakers: 0,
    };
    let language = fields
        .get("language")
        .cloned()
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "auto".into());
    let result = state
        .engine
        .transcribe_with(
            wav,
            &filename,
            &stt_model(&state, fields.get("model")),
            &language,
            false,
            &options,
        )
        .await
        .map_err(|error| {
            ApiError::unavailable(
                "transcription failed — is the engine running with a Whisper model?",
                error,
            )
        })?;

    let mut segments: Vec<TimedText> = super::audio::timed_segments(&result);
    let mut text = result.text.clone();
    if translate && !segments.is_empty() {
        let choice = crate::llm_settings::resolve(&state, None, None);
        let reply = state
            .engine
            .call_json(
                reqwest::Method::POST,
                "/llm/translate",
                Some(&json!({
                    "lines": segments.iter().map(|s| s.text.clone()).collect::<Vec<_>>(),
                    "target": "English",
                    "provider": choice.provider,
                    "model": choice.model,
                    "api_key": choice.api_key,
                    "base_url": choice.base_url,
                })),
            )
            .await
            .map_err(|error| ApiError::unavailable("translation needs the engine", error))?;
        if reply.status != 200 {
            let detail = reply
                .body
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("translation failed");
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                detail.to_string(),
            ));
        }
        if let Some(lines) = reply.body.get("lines").and_then(Value::as_array) {
            for (segment, line) in segments.iter_mut().zip(lines) {
                if let Some(line) = line.as_str() {
                    segment.text = line.to_string();
                }
            }
            text = segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
        }
    }
    let _ = state.db.add_audit(
        &actor.0,
        if translate {
            "openai.translate"
        } else {
            "openai.transcribe"
        },
        &filename,
        &format!("{} ms", result.duration_ms),
    );
    let cues = if segments.is_empty() {
        subtitles::whole_clip(&text, result.duration_ms)
    } else {
        segments.clone()
    };
    Ok(match format.as_str() {
        "text" => (
            [(
                axum::http::header::CONTENT_TYPE,
                "text/plain; charset=utf-8",
            )],
            text,
        )
            .into_response(),
        "srt" => (
            [(
                axum::http::header::CONTENT_TYPE,
                "text/plain; charset=utf-8",
            )],
            subtitles::to_srt(&cues),
        )
            .into_response(),
        "vtt" => (
            [(axum::http::header::CONTENT_TYPE, "text/vtt; charset=utf-8")],
            subtitles::to_vtt(&cues),
        )
            .into_response(),
        "verbose_json" => {
            let segment_json: Vec<Value> = cues
                .iter()
                .enumerate()
                .map(|(id, cue)| {
                    json!({
                        "id": id,
                        "start": cue.start_ms as f64 / 1000.0,
                        "end": cue.end_ms as f64 / 1000.0,
                        "text": cue.text,
                    })
                })
                .collect();
            let mut body = json!({
                "task": if translate { "translate" } else { "transcribe" },
                "language": if translate { "english".to_string() } else { result.language.clone() },
                "duration": result.duration_ms as f64 / 1000.0,
                "text": text,
                "segments": segment_json,
            });
            if words {
                let all: Vec<Value> = result
                    .segments
                    .iter()
                    .flat_map(|s| s.words.iter())
                    .map(|w| json!({ "word": w.word, "start": w.start_ms as f64 / 1000.0, "end": w.end_ms as f64 / 1000.0 }))
                    .collect();
                body["words"] = Value::Array(all);
            }
            Json(body).into_response()
        }
        _ => Json(json!({ "text": text })).into_response(),
    })
}

/// Extracts OpenAI-style model ids from the shared engine inventory:
/// TTS entries only (entries without a `kind` are kept), falling back to
/// the configured default engine when the engine is unreachable, so the
/// list is never empty.
pub fn model_ids(inventory: &Value, default_engine: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if let Some(models) = inventory.get("models").and_then(Value::as_array) {
        for model in models {
            let kind = model.get("kind").and_then(Value::as_str);
            if let Some(kind) = kind {
                if kind != "tts" {
                    continue;
                }
            }
            let id = model
                .get("name")
                .or_else(|| model.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty());
            if let Some(id) = id {
                if !ids.iter().any(|existing| existing == id) {
                    ids.push(id.to_string());
                }
            }
        }
    }
    if ids.is_empty() && !default_engine.is_empty() {
        ids.push(default_engine.to_string());
    }
    ids
}

pub fn models_list(inventory: &Value, default_engine: &str) -> Value {
    let data: Vec<Value> = model_ids(inventory, default_engine)
        .into_iter()
        .map(|id| json!({ "id": id, "object": "model", "created": 0, "owned_by": "notevoice" }))
        .collect();
    json!({ "object": "list", "data": data })
}

/// `GET /v1/audio/voices`: every voice a `/v1/audio/speech` call can name —
/// saved profiles, built-in presets and the OpenAI aliases — so clients can
/// offer a picker instead of hard-coding names.
async fn list_voices(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Value>> {
    let voices = state.db.list_voices(caller.filter(&state))?;
    let mut data: Vec<Value> = voices
        .iter()
        .map(|voice| {
            json!({
                "id": voice.id,
                "name": voice.name,
                "object": "voice",
                "type": if voice.is_preset { "preset" } else { "profile" },
                "language": voice.language,
                "engine": voice.engine,
                "description": voice.description,
                "cloned": voice.sample_path.is_some(),
            })
        })
        .collect();
    for alias in ["alloy", "echo", "fable", "onyx", "nova", "shimmer"] {
        let target = openai_voice_alias(alias).unwrap_or_default();
        if let Some(voice) = voices.iter().find(|v| v.name.eq_ignore_ascii_case(target)) {
            data.push(json!({
                "id": alias,
                "name": alias,
                "object": "voice",
                "type": "openai-alias",
                "alias_of": voice.id,
                "language": voice.language,
                "engine": voice.engine,
            }));
        }
    }
    Ok(Json(json!({ "object": "list", "data": data })))
}

async fn list_models(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let inventory = crate::routes::models::inventory(&state).await;
    Ok(Json(models_list(
        &inventory,
        &state.settings.default_tts_engine,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(json: Value) -> SpeechRequest {
        serde_json::from_value(json).expect("request")
    }

    #[test]
    fn empty_input_is_a_validation_error() {
        for body in [json!({ "model": "tts-1" }), json!({ "input": "  " })] {
            let error = validate_speech(&request(body)).unwrap_err();
            assert_eq!(error.status, StatusCode::BAD_REQUEST);
            assert!(
                error.message.contains("input is required"),
                "{}",
                error.message
            );
        }
    }

    #[test]
    fn unknown_formats_are_rejected_naming_supported_formats() {
        let error = validate_speech(&request(json!({
            "input": "hello", "response_format": "wma"
        })))
        .unwrap_err();
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
        assert!(error.message.contains("wma"), "{}", error.message);
        assert!(error.message.contains("mp3"), "{}", error.message);
    }

    #[test]
    fn openai_formats_validate() {
        for format in ["mp3", "opus", "aac", "flac", "pcm"] {
            let (_, parsed) = validate_speech(&request(
                json!({ "input": "hi", "response_format": format }),
            ))
            .unwrap();
            assert_eq!(parsed, format);
        }
    }

    #[test]
    fn wav_and_omitted_format_validate() {
        let (input, format) = validate_speech(&request(json!({ "input": " hi " }))).unwrap();
        assert_eq!(input, "hi");
        assert_eq!(format, "wav");
        let (_, format) =
            validate_speech(&request(json!({ "input": "hi", "response_format": "WAV" }))).unwrap();
        assert_eq!(format, "wav");
    }

    #[test]
    fn models_list_shape_and_tts_filter() {
        let inventory = json!({
            "models": [
                { "name": "kokoro", "kind": "tts" },
                { "name": "whisper-base", "kind": "stt" },
                { "id": "piper", "kind": "tts" },
                { "name": "kokoro", "kind": "tts" }
            ]
        });
        let list = models_list(&inventory, "kokoro");
        assert_eq!(list["object"], "list");
        let data = list["data"].as_array().expect("data array");
        assert_eq!(data.len(), 2);
        for entry in data {
            assert_eq!(entry["object"], "model");
            assert!(entry["id"].is_string());
        }
        assert_eq!(data[0]["id"], "kokoro");
        assert_eq!(data[1]["id"], "piper");
    }

    #[test]
    fn models_list_falls_back_to_default_engine() {
        let list = models_list(&json!({ "models": [] }), "kokoro");
        let data = list["data"].as_array().expect("data array");
        assert_eq!(data.len(), 1);
        assert_eq!(data[0]["id"], "kokoro");
        assert_eq!(data[0]["object"], "model");
    }
}
