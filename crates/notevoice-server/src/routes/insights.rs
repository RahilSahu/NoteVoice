//! Meeting chat: grounded question answering over one transcript, fully local.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Actor;
use crate::error::{ApiError, ApiResult};
use crate::routes::timestamp;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/meetings/:id/chat", post(chat))
}

#[derive(Deserialize)]
struct ChatRequest {
    question: String,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

async fn chat(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
    Json(request): Json<ChatRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if request.question.trim().is_empty() {
        return Err(ApiError::bad_request("question is required"));
    }
    let meeting = state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;
    let segments = state.db.list_segments(&id)?;
    if segments.is_empty() {
        return Err(ApiError::bad_request("meeting has no transcript yet"));
    }

    let transcript = segments
        .iter()
        .map(|segment| {
            format!(
                "[{}] {}: {}",
                timestamp(segment.start_ms),
                segment.speaker,
                segment.text.trim()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let choice = crate::llm_settings::resolve(
        &state,
        request.provider.as_deref(),
        request.model.as_deref(),
    );
    let answer = state
        .engine
        .chat_with(
            request.question.trim(),
            &transcript,
            &choice.provider,
            &choice.model,
            &choice.api_key,
            &choice.base_url,
        )
        .await?;

    state
        .db
        .add_audit(&actor.0, "meeting.chat", &id, request.question.trim())?;

    Ok((
        StatusCode::OK,
        Json(json!({
            "meeting_id": id,
            "title": meeting.title,
            "question": request.question,
            "answer": answer.get("answer").cloned().unwrap_or(Value::Null),
            "citations": answer.get("citations").cloned().unwrap_or_else(|| json!([])),
            "provider": answer.get("provider").cloned().unwrap_or(Value::Null),
            "model": answer.get("model").cloned().unwrap_or(Value::Null),
            "grounded": answer.get("grounded").cloned().unwrap_or(json!(false)),
        })),
    ))
}
