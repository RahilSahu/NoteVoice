//! Voice profiles: presets, zero-shot cloning samples, personas, effects
//! defaults, and portable profile import/export.

use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use notevoice_core::base64;
use notevoice_core::models::*;
use notevoice_core::stories::VoiceSample;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::routes::{collect_multipart, safe_filename};
use crate::state::AppState;
use notevoice_core::db::Owned;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/voices", get(list_voices).post(create_voice))
        .route("/voices/upload", post(upload_voice))
        .route("/voices/import", post(create_voice))
        .route(
            "/voices/:id",
            get(get_voice).patch(update_voice).delete(delete_voice),
        )
        .route("/voices/:id/samples", get(list_samples).post(add_sample))
        .route(
            "/voices/:id/samples/:sample_id",
            axum::routing::delete(delete_sample),
        )
        .route("/voices/:id/export", get(export_voice))
}

async fn list_voices(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Value>> {
    let voices = state.db.list_voices(caller.filter(&state))?;
    Ok(Json(json!({ "voices": voices, "count": voices.len() })))
}

async fn get_voice(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Voice>> {
    state
        .db
        .get_voice(&id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("voice"))
}

#[derive(Deserialize)]
struct VoicePatch {
    name: Option<String>,
    description: Option<String>,
    persona: Option<String>,
    language: Option<String>,
    default_effects: Option<Vec<Effect>>,
}

async fn update_voice(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<VoicePatch>,
) -> ApiResult<Json<Voice>> {
    state
        .db
        .update_voice(
            &id,
            patch.name.as_deref(),
            patch.description.as_deref(),
            patch.persona.as_deref(),
            patch.language.as_deref(),
            patch.default_effects.as_deref(),
        )?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("voice"))
}

async fn delete_voice(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let voice = state
        .db
        .get_voice(&id)?
        .ok_or_else(|| ApiError::not_found("voice"))?;
    if voice.is_preset {
        return Err(ApiError::conflict("preset voices cannot be deleted"));
    }
    if let Some(path) = voice.sample_path {
        std::fs::remove_file(path).ok();
    }
    state.db.delete_voice(&id)?;
    state
        .db
        .add_audit(&actor.0, "voice.delete", &id, &voice.name)?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

/// Writes an optional base64 reference sample to the voice sample directory.
fn write_sample(state: &AppState, payload: &NewVoice) -> ApiResult<(Option<String>, f64)> {
    let Some(encoded) = payload.sample_base64.as_ref() else {
        return Ok((None, payload.sample_seconds));
    };
    let bytes = base64::decode(encoded).map_err(ApiError::bad_request)?;
    if bytes.len() < 44 {
        return Err(ApiError::bad_request(
            "reference sample is not a valid audio file",
        ));
    }
    if bytes.len() > state.settings.max_upload_mb * 1024 * 1024 {
        return Err(ApiError::bad_request("reference sample is too large"));
    }
    std::fs::create_dir_all(state.settings.voice_samples_dir())?;
    let name = format!("{}.wav", uuid::Uuid::new_v4());
    let path = state.settings.voice_samples_dir().join(name);
    std::fs::write(&path, &bytes)?;
    let seconds = if payload.sample_seconds > 0.0 {
        payload.sample_seconds
    } else {
        estimate_seconds(&bytes)
    };
    Ok((Some(path.to_string_lossy().to_string()), seconds))
}

fn estimate_seconds(wav: &[u8]) -> f64 {
    let duration_ms = notevoice_core::engine::wav_duration_ms(wav);
    duration_ms as f64 / 1000.0
}

async fn create_voice(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Extension(caller): Extension<Caller>,
    Json(payload): Json<NewVoice>,
) -> ApiResult<(StatusCode, Json<Voice>)> {
    if payload.name.trim().is_empty() {
        return Err(ApiError::bad_request("voice name is required"));
    }
    if let Some(encoded) = &payload.sample_base64 {
        if encoded.len() > 32 * 1024 * 1024 {
            return Err(ApiError::bad_request("reference sample is too large"));
        }
    }
    let (sample_path, seconds) = write_sample(&state, &payload)?;
    let mut payload = payload;
    payload.sample_seconds = seconds;
    let voice = state.db.create_voice(&payload, sample_path)?;
    state.db.set_owner(Owned::Voice, &voice.id, &caller.owner)?;
    state
        .db
        .add_audit(&actor.0, "voice.create", &voice.id, &voice.name)?;
    Ok((StatusCode::CREATED, Json(voice)))
}

async fn upload_voice(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Extension(caller): Extension<Caller>,
    multipart: Multipart,
) -> ApiResult<(StatusCode, Json<Voice>)> {
    let (file, fields) =
        collect_multipart(multipart, state.settings.max_upload_mb * 1024 * 1024).await?;
    let (_, bytes) = file.ok_or_else(|| ApiError::bad_request("reference sample is required"))?;

    let name = fields
        .get("name")
        .cloned()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("voice name is required"))?;

    std::fs::create_dir_all(state.settings.voice_samples_dir())?;
    let filename = format!("{}.wav", uuid::Uuid::new_v4());
    let path = state.settings.voice_samples_dir().join(filename);
    std::fs::write(&path, &bytes)?;

    let payload = NewVoice {
        name,
        description: fields.get("description").cloned().unwrap_or_default(),
        language: fields
            .get("language")
            .cloned()
            .unwrap_or_else(|| "en".into()),
        engine: fields
            .get("engine")
            .cloned()
            .unwrap_or_else(|| "kokoro".into()),
        persona: fields.get("persona").cloned().unwrap_or_default(),
        default_effects: Vec::new(),
        sample_base64: None,
        sample_seconds: estimate_seconds(&bytes),
    };
    let voice = state
        .db
        .create_voice(&payload, Some(path.to_string_lossy().to_string()))?;
    state.db.set_owner(Owned::Voice, &voice.id, &caller.owner)?;
    state
        .db
        .add_audit(&actor.0, "voice.clone", &voice.id, &voice.name)?;
    Ok((StatusCode::CREATED, Json(voice)))
}

async fn list_samples(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let samples = state.db.list_voice_samples(&id)?;
    Ok(Json(json!({ "samples": samples, "count": samples.len() })))
}

/// Adds another reference clip to a profile (multi-sample cloning).
async fn add_sample(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
    multipart: Multipart,
) -> ApiResult<(StatusCode, Json<VoiceSample>)> {
    let voice = state
        .db
        .get_voice(&id)?
        .ok_or_else(|| ApiError::not_found("voice"))?;
    if voice.is_preset {
        return Err(ApiError::conflict(
            "preset voices cannot be cloned — create a profile first",
        ));
    }
    let (file, _fields) =
        collect_multipart(multipart, state.settings.max_upload_mb * 1024 * 1024).await?;
    let (_, bytes) = file.ok_or_else(|| ApiError::bad_request("reference sample is required"))?;
    if bytes.len() < 44 {
        return Err(ApiError::bad_request(
            "reference sample is not a valid audio file",
        ));
    }
    std::fs::create_dir_all(state.settings.voice_samples_dir())?;
    let path = state
        .settings
        .voice_samples_dir()
        .join(format!("{}.wav", uuid::Uuid::new_v4()));
    std::fs::write(&path, &bytes)?;
    let seconds = estimate_seconds(&bytes);
    let sample = state
        .db
        .add_voice_sample(&id, &path.to_string_lossy(), seconds)?;
    state.db.add_audit(
        &actor.0,
        "voice.sample.add",
        &voice.id,
        &format!("{seconds:.1}s"),
    )?;
    Ok((StatusCode::CREATED, Json(sample)))
}

async fn delete_sample(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((voice_id, sample_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    // The sample must belong to the voice in the path (the voice is what the
    // ownership guard checked).
    if !state
        .db
        .list_voice_samples(&voice_id)?
        .iter()
        .any(|sample| sample.id == sample_id)
    {
        return Err(ApiError::not_found("voice sample"));
    }
    let path = state
        .db
        .delete_voice_sample(&sample_id)?
        .ok_or_else(|| ApiError::not_found("voice sample"))?;
    // Only ever remove files inside the managed sample directory.
    let managed = state.settings.voice_samples_dir();
    let candidate = std::path::PathBuf::from(&path);
    if candidate.starts_with(&managed) {
        std::fs::remove_file(&candidate).ok();
    }
    state
        .db
        .add_audit(&actor.0, "voice.sample.delete", &voice_id, &path)?;
    Ok(Json(json!({ "deleted": true, "id": sample_id })))
}

async fn export_voice(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let voice = state
        .db
        .get_voice(&id)?
        .ok_or_else(|| ApiError::not_found("voice"))?;

    let mut sample_base64 = None;
    let mut sample_bytes = 0usize;
    if let Some(path) = &voice.sample_path {
        if let Ok(bytes) = std::fs::read(path) {
            sample_bytes = bytes.len();
            if bytes.len() <= 24 * 1024 * 1024 {
                sample_base64 = Some(base64::encode(&bytes));
            }
        }
    }

    let samples = state.db.list_voice_samples(&id)?;

    Ok(Json(json!({
        "format": "notevoice.voice.v1",
        "samples": samples,
        "name": voice.name,
        "description": voice.description,
        "language": voice.language,
        "engine": voice.engine,
        "persona": voice.persona,
        "default_effects": voice.default_effects,
        "sample_seconds": voice.sample_seconds,
        "sample_bytes": sample_bytes,
        "sample_base64": sample_base64,
        "file": safe_filename(&voice.name),
    })))
}
