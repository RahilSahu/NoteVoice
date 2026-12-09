//! Speech synthesis queue, generation versions, dictation captures.

use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use notevoice_core::models::*;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::routes::{binary_response, collect_multipart};
use crate::state::AppState;
use notevoice_core::db::Owned;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tts", post(create_generation))
        .route("/generations", get(list_generations))
        .route(
            "/generations/:id",
            get(get_generation).delete(delete_generation),
        )
        .route("/generations/:id/audio", get(get_generation_audio))
        .route("/generations/:id/retry", post(retry_generation))
        .route("/generations/:id/variation", post(create_variation))
        .route("/generations/:id/favorite", patch(favorite_generation))
        .route("/transcribe", post(transcribe))
        .route("/captures", get(list_captures))
        .route(
            "/captures/:id",
            patch(update_capture).delete(delete_capture),
        )
        .route("/captures/:id/transcript", get(capture_transcript))
        .route("/captures/:id/retranscribe", post(retranscribe_capture))
        .route("/captures/:id/refine", post(refine_capture))
        .route("/captures/:id/speak", post(speak_capture))
}

const MAX_TTS_CHARS: usize = 50_000;

async fn create_generation(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Extension(actor): Extension<Actor>,
    Json(mut payload): Json<NewGeneration>,
) -> ApiResult<(StatusCode, Json<Generation>)> {
    if payload.text.trim().is_empty() {
        return Err(ApiError::bad_request("text is required"));
    }
    if payload.text.chars().count() > MAX_TTS_CHARS {
        return Err(ApiError::bad_request(format!(
            "text exceeds the {MAX_TTS_CHARS} character limit"
        )));
    }

    // A cloned voice is personal data: only its owner may speak with it.
    crate::auth::ensure_voice_visible(&state, &caller, payload.voice_id.as_deref())?;

    // Optional personality rewrite before synthesis (local LLM).
    if payload.persona {
        if let Some(voice_id) = &payload.voice_id {
            if let Some(voice) = state.db.get_voice(voice_id)? {
                if !voice.persona.trim().is_empty() {
                    payload.text = state
                        .engine
                        .refine(&payload.text, "persona", &voice.persona)
                        .await?;
                }
            }
        }
    }

    let generation = state
        .db
        .create_generation(&payload, &state.settings.default_tts_engine)?;
    state
        .db
        .set_owner(Owned::Generation, &generation.id, &caller.owner)?;
    state
        .queue
        .enqueue(&generation.id)
        .await
        .map_err(ApiError::from)?;
    state.db.add_audit(
        &actor.0,
        "generation.create",
        &generation.id,
        &format!("{} chars", payload.text.chars().count()),
    )?;
    let generation = state
        .db
        .get_generation(&generation.id)?
        .unwrap_or(generation);
    Ok((StatusCode::ACCEPTED, Json(generation)))
}

#[derive(Deserialize)]
struct GenerationQuery {
    limit: Option<i64>,
    favorites: Option<bool>,
}

async fn list_generations(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Query(params): Query<GenerationQuery>,
) -> ApiResult<Json<Value>> {
    let generations = state.db.list_generations(
        params.limit.unwrap_or(50),
        params.favorites.unwrap_or(false),
        caller.filter(&state),
    )?;
    Ok(Json(json!({ "generations": generations })))
}

async fn get_generation(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Generation>> {
    state
        .db
        .get_generation(&id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("generation"))
}

#[derive(Deserialize, Default)]
pub(crate) struct FormatQuery {
    #[serde(default)]
    pub format: Option<String>,
}

/// Encodes WAV bytes for download in `?format=` (wav when omitted).
pub(crate) async fn encode_for_download(
    bytes: Vec<u8>,
    format: Option<&str>,
    name: &str,
    meta: notevoice_core::transcode::Metadata,
) -> ApiResult<axum::response::Response> {
    use notevoice_core::transcode::{self, Format};
    let format = match format.map(str::trim).filter(|f| !f.is_empty()) {
        None => Format::Wav,
        Some(value) => Format::parse(value).ok_or_else(|| {
            ApiError::bad_request(format!(
                "unknown format '{value}' (use {})",
                transcode::ALL.join(", ")
            ))
        })?,
    };
    if format.needs_ffmpeg() && !transcode::available() {
        return Err(ApiError::bad_request(format!(
            "{} export needs ffmpeg on the NoteVoice host (install it or set NOTEVOICE_FFMPEG)",
            format.extension()
        )));
    }
    let encoded = transcode::transcode(bytes, format, &meta)
        .await
        .map_err(|error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}")))?;
    let filename = format!("{name}.{}", format.extension());
    if format == Format::Wav {
        Ok(binary_response(encoded, format.content_type(), &filename))
    } else {
        Ok(super::attachment_response(
            encoded,
            format.content_type(),
            &filename,
        ))
    }
}

async fn get_generation_audio(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<FormatQuery>,
) -> ApiResult<axum::response::Response> {
    let generation = state
        .db
        .get_generation(&id)?
        .ok_or_else(|| ApiError::not_found("generation"))?;
    if generation.status != "completed" {
        return Err(ApiError::conflict(format!(
            "generation is {} — audio is not ready",
            generation.status
        )));
    }
    let path = generation
        .audio_path
        .ok_or_else(|| ApiError::not_found("audio"))?;
    let bytes = std::fs::read(&path).map_err(|_| ApiError::not_found("audio file"))?;
    let meta = notevoice_core::transcode::Metadata {
        title: generation.text.chars().take(80).collect(),
        artist: "NoteVoice".into(),
        ..Default::default()
    };
    encode_for_download(bytes, query.format.as_deref(), &id, meta).await
}

async fn retry_generation(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Generation>> {
    let generation = state
        .db
        .get_generation(&id)?
        .ok_or_else(|| ApiError::not_found("generation"))?;
    state
        .db
        .set_generation_status(&id, "queued", None, None, 0, generation.sample_rate)?;
    state.queue.enqueue(&id).await.map_err(ApiError::from)?;
    Ok(Json(state.db.get_generation(&id)?.unwrap_or(generation)))
}

#[derive(Deserialize)]
struct VariationRequest {
    #[serde(default)]
    effects: Option<Vec<Effect>>,
    #[serde(default)]
    retain_text: Option<bool>,
}

async fn create_variation(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Json(request): Json<VariationRequest>,
) -> ApiResult<(StatusCode, Json<Generation>)> {
    let source = state
        .db
        .get_generation(&id)?
        .ok_or_else(|| ApiError::not_found("generation"))?;
    let effects = request.effects.unwrap_or_else(|| source.effects.clone());
    let payload = NewGeneration {
        text: source.text.clone(),
        voice_id: source.voice_id.clone(),
        engine: Some(source.engine.clone()),
        effects,
        version_of: Some(source.id.clone()),
        take: Some(source.take + 1),
        seed: Some(chrono::Utc::now().timestamp_millis().rem_euclid(1_000_000)),
        persona: false,
    };
    let generation = state
        .db
        .create_generation(&payload, &state.settings.default_tts_engine)?;
    state
        .db
        .set_owner(Owned::Generation, &generation.id, &caller.owner)?;
    state
        .queue
        .enqueue(&generation.id)
        .await
        .map_err(ApiError::from)?;
    let _ = request.retain_text;
    Ok((StatusCode::ACCEPTED, Json(generation)))
}

#[derive(Deserialize)]
struct FavoriteRequest {
    favorite: bool,
}

async fn favorite_generation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<FavoriteRequest>,
) -> ApiResult<Json<Value>> {
    if !state.db.set_generation_favorite(&id, request.favorite)? {
        return Err(ApiError::not_found("generation"));
    }
    Ok(Json(json!({ "id": id, "favorite": request.favorite })))
}

async fn delete_generation(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let generation = state
        .db
        .get_generation(&id)?
        .ok_or_else(|| ApiError::not_found("generation"))?;
    if let Some(path) = generation.audio_path {
        std::fs::remove_file(path).ok();
    }
    state.db.delete_generation(&id)?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

// ------------------------------------------------------------------ captures

async fn transcribe(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    multipart: Multipart,
) -> ApiResult<(StatusCode, Json<Capture>)> {
    let (file, fields) =
        collect_multipart(multipart, state.settings.max_upload_mb * 1024 * 1024).await?;
    let (filename, bytes) = file.ok_or_else(|| ApiError::bad_request("audio file is required"))?;
    let bytes = notevoice_core::transcode::decode_to_wav(bytes)
        .await
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    let model = fields
        .get("model")
        .cloned()
        .unwrap_or_else(|| state.settings.default_stt_model.clone());
    let language = fields
        .get("language")
        .cloned()
        .unwrap_or_else(|| "auto".into());
    let diarize = fields.get("diarize").map(|v| v == "true").unwrap_or(false);
    let options = notevoice_core::engine::SttOptions {
        engine: fields.get("engine").cloned().unwrap_or_default(),
        timestamps: fields.get("timestamps").cloned().unwrap_or_default(),
        speakers: 0,
    };

    let result = state
        .engine
        .transcribe_with(
            bytes.clone(),
            &filename,
            &model,
            &language,
            diarize,
            &options,
        )
        .await?;

    std::fs::create_dir_all(state.settings.recordings_dir())?;
    let id = uuid::Uuid::new_v4().to_string();
    let path = state.settings.recordings_dir().join(format!("{id}.wav"));
    std::fs::write(&path, &bytes)?;

    let segments = timed_segments(&result);
    let mut capture = state.db.create_capture_timed(
        &result.text,
        Some(path.to_string_lossy().to_string()),
        result.duration_ms,
        &result.model,
        &result.language,
        &segments,
    )?;
    state
        .db
        .set_owner(Owned::Capture, &capture.id, &caller.owner)?;

    // Dictation refinement: strip fillers and false starts before paste.
    if fields.get("refine").map(|v| v == "true").unwrap_or(false) {
        if let Ok(refined) = state
            .engine
            .refine(&capture.transcript, "dictation", "")
            .await
        {
            state
                .db
                .update_capture(&capture.id, None, Some(&refined), None, None)?;
            capture = state.db.get_capture(&capture.id)?.unwrap_or(capture);
        }
    }
    Ok((StatusCode::CREATED, Json(capture)))
}

#[derive(Deserialize)]
struct CaptureQuery {
    limit: Option<i64>,
}

async fn list_captures(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Query(params): Query<CaptureQuery>,
) -> ApiResult<Json<Value>> {
    let captures = state
        .db
        .list_captures(params.limit.unwrap_or(100), caller.filter(&state))?;
    Ok(Json(json!({ "captures": captures })))
}

#[derive(Deserialize)]
struct CapturePatch {
    transcript: Option<String>,
    refined: Option<String>,
}

async fn update_capture(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<CapturePatch>,
) -> ApiResult<Json<Value>> {
    if !state.db.update_capture(
        &id,
        patch.transcript.as_deref(),
        patch.refined.as_deref(),
        None,
        None,
    )? {
        return Err(ApiError::not_found("capture"));
    }
    Ok(Json(json!({ "updated": true, "id": id })))
}

async fn delete_capture(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !state.db.delete_capture(&id)? {
        return Err(ApiError::not_found("capture"));
    }
    Ok(Json(json!({ "deleted": true, "id": id })))
}

#[derive(Deserialize)]
struct RetranscribeRequest {
    model: Option<String>,
    language: Option<String>,
}

async fn retranscribe_capture(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<RetranscribeRequest>,
) -> ApiResult<Json<Capture>> {
    let capture = state
        .db
        .get_capture(&id)?
        .ok_or_else(|| ApiError::not_found("capture"))?;
    let path = capture
        .audio_path
        .clone()
        .ok_or_else(|| ApiError::bad_request("capture has no stored audio"))?;
    let bytes = std::fs::read(&path).map_err(|_| ApiError::not_found("capture audio file"))?;
    let model = request
        .model
        .unwrap_or_else(|| state.settings.default_stt_model.clone());
    let language = request.language.unwrap_or_else(|| capture.language.clone());

    let result = state
        .engine
        .transcribe(bytes, "capture.wav", &model, &language, false)
        .await?;
    state.db.update_capture(
        &id,
        Some(&result.text),
        Some(""),
        None,
        Some(result.duration_ms),
    )?;
    state
        .db
        .set_capture_segments(&id, &timed_segments(&result))?;
    state
        .db
        .get_capture(&id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("capture"))
}

pub(crate) fn timed_segments(
    result: &notevoice_core::engine::SttResponse,
) -> Vec<notevoice_core::models::TimedText> {
    result
        .segments
        .iter()
        .filter(|segment| !segment.text.trim().is_empty())
        .map(|segment| notevoice_core::models::TimedText {
            start_ms: segment.start_ms,
            end_ms: segment.end_ms,
            text: segment.text.trim().to_string(),
        })
        .collect()
}

#[derive(Deserialize, Default)]
struct TranscriptQuery {
    #[serde(default)]
    format: Option<String>,
}

/// A capture's timed transcript as JSON, SRT, WebVTT or plain text.
async fn capture_transcript(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<TranscriptQuery>,
) -> ApiResult<axum::response::Response> {
    use notevoice_core::subtitles;
    let capture = state
        .db
        .get_capture(&id)?
        .ok_or_else(|| ApiError::not_found("capture"))?;
    let text = if capture.refined.trim().is_empty() {
        &capture.transcript
    } else {
        &capture.refined
    };
    let cues = if capture.segments.is_empty() {
        subtitles::whole_clip(text, capture.duration_ms)
    } else {
        capture.segments.clone()
    };
    let name = format!("capture-{}", &id[..8.min(id.len())]);
    match query.format.as_deref().unwrap_or("json") {
        "json" => Ok(Json(
            json!({ "id": id, "text": text, "segments": cues, "duration_ms": capture.duration_ms }),
        )
        .into_response()),
        "srt" => Ok(super::attachment_response(
            subtitles::to_srt(&cues).into_bytes(),
            "application/x-subrip",
            &format!("{name}.srt"),
        )),
        "vtt" => Ok(super::attachment_response(
            subtitles::to_vtt(&cues).into_bytes(),
            "text/vtt",
            &format!("{name}.vtt"),
        )),
        "txt" => Ok(super::attachment_response(
            subtitles::to_txt(&cues).into_bytes(),
            "text/plain; charset=utf-8",
            &format!("{name}.txt"),
        )),
        other => Err(ApiError::bad_request(format!(
            "unknown format '{other}' (json, srt, vtt or txt)"
        ))),
    }
}

#[derive(Deserialize)]
struct RefineRequest {
    #[serde(default)]
    level: Option<String>,
}

async fn refine_capture(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<RefineRequest>,
) -> ApiResult<Json<Capture>> {
    let capture = state
        .db
        .get_capture(&id)?
        .ok_or_else(|| ApiError::not_found("capture"))?;
    let level = request.level.unwrap_or_else(|| "dictation".into());
    let source = if capture.refined.trim().is_empty() {
        capture.transcript.clone()
    } else {
        capture.refined.clone()
    };
    let refined = state.engine.refine(&source, &level, "").await?;
    state
        .db
        .update_capture(&id, None, Some(&refined), None, None)?;
    state
        .db
        .get_capture(&id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("capture"))
}

#[derive(Deserialize)]
struct SpeakCaptureRequest {
    voice_id: Option<String>,
    engine: Option<String>,
    #[serde(default)]
    effects: Vec<Effect>,
}

async fn speak_capture(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Json(request): Json<SpeakCaptureRequest>,
) -> ApiResult<(StatusCode, Json<Generation>)> {
    let capture = state
        .db
        .get_capture(&id)?
        .ok_or_else(|| ApiError::not_found("capture"))?;
    let text = if capture.refined.trim().is_empty() {
        capture.transcript.clone()
    } else {
        capture.refined.clone()
    };
    if text.trim().is_empty() {
        return Err(ApiError::bad_request("capture is empty"));
    }
    crate::auth::ensure_voice_visible(&state, &caller, request.voice_id.as_deref())?;
    let payload = NewGeneration {
        text,
        voice_id: request.voice_id,
        engine: request.engine,
        effects: request.effects,
        version_of: None,
        take: None,
        seed: None,
        persona: false,
    };
    let generation = state
        .db
        .create_generation(&payload, &state.settings.default_tts_engine)?;
    state
        .db
        .set_owner(Owned::Generation, &generation.id, &caller.owner)?;
    state
        .queue
        .enqueue(&generation.id)
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::ACCEPTED, Json(generation)))
}
