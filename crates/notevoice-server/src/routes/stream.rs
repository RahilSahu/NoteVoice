//! Live meeting transcription: the browser (or the C++ capture helper) posts
//! short WAV chunks and receives partial transcripts, which are written to the
//! meeting as timestamped segments as they become final.

use axum::extract::{Multipart, Path, State};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use notevoice_core::models::NewSegment;

use crate::error::{ApiError, ApiResult};
use crate::routes::collect_multipart;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/meetings/:id/stream", post(stream_chunk))
}

async fn stream_chunk(
    State(state): State<AppState>,
    Path(id): Path<String>,
    multipart: Multipart,
) -> ApiResult<Json<Value>> {
    state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;

    let (file, fields) = collect_multipart(multipart, 32 * 1024 * 1024).await?;
    let (filename, bytes) = file.ok_or_else(|| ApiError::bad_request("audio chunk is required"))?;
    if bytes.len() < 44 {
        return Err(ApiError::bad_request("audio chunk is not a WAV file"));
    }
    let _ = filename;

    let model = fields
        .get("model")
        .cloned()
        .unwrap_or_else(|| state.settings.default_stt_model.clone());
    let language = fields
        .get("language")
        .cloned()
        .unwrap_or_else(|| "auto".into());
    let final_chunk = fields
        .get("final")
        .map(|value| value == "true")
        .unwrap_or(false);

    let payload = state
        .engine
        .transcribe_chunk(bytes, &id, &model, &language, final_chunk)
        .await?;

    // New segments only: a rolling ASR window overlaps the previous one.
    let existing = state.db.list_segments(&id)?;
    let last_end = existing
        .iter()
        .map(|segment| segment.end_ms)
        .max()
        .unwrap_or(0);
    let mut created = Vec::new();
    if let Some(segments) = payload.get("segments").and_then(Value::as_array) {
        for segment in segments {
            let start_ms = segment
                .get("start_ms")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            let end_ms = segment
                .get("end_ms")
                .and_then(Value::as_i64)
                .unwrap_or(start_ms + 500)
                .max(start_ms + 1);
            let text = segment
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() || end_ms <= last_end {
                continue;
            }
            let speaker = segment
                .get("speaker")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("Speaker 1")
                .to_string();
            let new_segment = NewSegment {
                start_ms,
                end_ms,
                speaker: Some(speaker),
                text,
                confidence: 0.85,
                source: Some("live".into()),
            };
            created.push(state.db.add_segment(&id, &new_segment)?);
        }
    }

    Ok(Json(json!({
        "meeting_id": id,
        "partial": payload.get("partial").cloned().unwrap_or(Value::Null),
        "final": final_chunk,
        "model": payload.get("model").cloned().unwrap_or(Value::Null),
        "segments": created,
    })))
}
