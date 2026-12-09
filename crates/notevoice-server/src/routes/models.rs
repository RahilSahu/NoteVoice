//! Model management: inventory, disk accounting, opt-in download and unload.
//! The gateway proxies the engine's on-device registry; no request leaves the
//! deployment except an explicitly requested model download.

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Actor;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/models", get(list_models))
        .route("/models/:name/download", post(download_model))
        .route("/models/:name/unload", post(unload_model))
}

/// The engine inventory as served by `GET /models`, shared with the
/// OpenAI-compatible `GET /v1/models` so both surfaces list the same models.
pub(crate) async fn inventory(state: &AppState) -> Value {
    match state.engine.models().await {
        Ok(value) => value,
        Err(error) => json!({
            "models": [],
            "available": false,
            "error": format!("{error:#}"),
        }),
    }
}

async fn list_models(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(inventory(&state).await))
}

#[derive(Deserialize, Default)]
struct DownloadRequest {
    #[serde(default)]
    url: String,
}

async fn download_model(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
    Json(request): Json<DownloadRequest>,
) -> ApiResult<Json<Value>> {
    if !request.url.is_empty() {
        return Err(ApiError::bad_request(
            "custom download URLs are not accepted; install a pinned catalogue model (POST /api/v1/hub/install)",
        ));
    }
    let reply = state
        .engine
        .call_json(
            reqwest::Method::POST,
            "/hub/install",
            Some(&serde_json::json!({ "id": name })),
        )
        .await
        .map_err(|error| {
            ApiError::unavailable("the inference engine is unreachable", format!("{error:#}"))
        })?;
    if !(200..300).contains(&reply.status) {
        let detail = reply
            .body
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or("install refused")
            .to_string();
        let status = axum::http::StatusCode::from_u16(reply.status)
            .unwrap_or(axum::http::StatusCode::BAD_REQUEST);
        return Err(ApiError::new(status, detail));
    }
    state
        .db
        .add_audit(&actor.0, "model.install", &name, "queued")?;
    Ok(Json(reply.body))
}

async fn unload_model(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let result = state
        .engine
        .unload_model(&name)
        .await
        .map_err(|error| ApiError::bad_request(format!("{error:#}")))?;
    state
        .db
        .add_audit(&actor.0, "model.unload", &name, "freed")?;
    Ok(Json(result))
}
