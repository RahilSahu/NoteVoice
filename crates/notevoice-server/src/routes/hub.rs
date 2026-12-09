//! Model hub, offline mode and capability readiness (proxied to the engine).
//!
//! Reads need `read`; installing, deleting, packs and the offline switch need
//! `admin` (see `auth::required_scope`). Every mutation is audited. The
//! engine's own status codes pass through, so the console can tell "offline
//! mode is on" (403) from "unknown model" (404) or "download running" (409).

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::Actor;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/hub/catalog", get(catalog))
        .route("/hub/status", get(status))
        .route("/hub/system", get(system))
        .route("/hub/install", post(install))
        .route("/hub/jobs", get(jobs))
        .route("/hub/jobs/:id", get(job).delete(cancel))
        .route("/hub/models/:id", delete(remove))
        .route("/hub/policy", get(policy).post(set_policy))
        .route("/hub/packs", get(packs))
        .route("/hub/packs/export", post(export))
        .route("/hub/packs/import", post(import))
        .route("/hub/packs/:name", get(download_pack))
        .route("/hub/scan", post(scan))
        .route("/hub/llm", get(llm))
        .route("/hub/llm/stop", post(llm_stop))
        .route("/readiness", get(readiness))
        .route("/voice-design/starting-points", get(design_points))
        .route("/voice-design/describe", post(design_describe))
}

type Reply = ApiResult<(StatusCode, Json<Value>)>;

async fn forward(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Reply {
    let reply = state
        .engine
        .call_json(method, path, body.as_ref())
        .await
        .map_err(|error| {
            ApiError::unavailable(
                "the inference engine is unreachable — start it (make dev / the desktop app) and retry",
                format!("{error:#}"),
            )
        })?;
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
    if status.is_server_error() && status != StatusCode::SERVICE_UNAVAILABLE {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "the inference engine failed",
        ));
    }
    let mut body = reply.body;
    // The engine (FastAPI) says `detail`; the gateway's error shape is `error`.
    if !status.is_success() {
        if let Some(detail) = body.get("detail").cloned() {
            let message = match detail {
                Value::String(text) => text,
                other => other.to_string(),
            };
            body = json!({ "error": message });
        }
    }
    Ok((status, Json(body)))
}

fn audit(
    state: &AppState,
    actor: &Actor,
    action: &str,
    target: &str,
    detail: &str,
    status: StatusCode,
) {
    if status.is_success() {
        let _ = state.db.add_audit(&actor.0, action, target, detail);
    }
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Deserialize, Default)]
struct CatalogQuery {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    q: String,
    #[serde(default)]
    installed: bool,
}

async fn catalog(State(state): State<AppState>, Query(query): Query<CatalogQuery>) -> Reply {
    let path = format!(
        "/hub/catalog?kind={}&q={}&installed={}",
        encode(&query.kind),
        encode(&query.q),
        query.installed
    );
    forward(&state, reqwest::Method::GET, &path, None).await
}

async fn status(State(state): State<AppState>) -> Reply {
    forward(&state, reqwest::Method::GET, "/hub/status", None).await
}

#[derive(Deserialize, Default)]
struct SystemQuery {
    #[serde(default)]
    probe: bool,
}

async fn system(State(state): State<AppState>, Query(query): Query<SystemQuery>) -> Reply {
    forward(
        &state,
        reqwest::Method::GET,
        &format!("/hub/system?probe={}", query.probe),
        None,
    )
    .await
}

#[derive(Deserialize)]
struct InstallRequest {
    id: String,
}

fn valid_id(id: &str) -> ApiResult<()> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        Err(ApiError::bad_request("invalid model id"))
    }
}

async fn install(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(request): Json<InstallRequest>,
) -> Reply {
    valid_id(&request.id)?;
    let (status, body) = forward(
        &state,
        reqwest::Method::POST,
        "/hub/install",
        Some(json!({ "id": request.id })),
    )
    .await?;
    audit(
        &state,
        &actor,
        "model.install",
        &request.id,
        "queued",
        status,
    );
    Ok((status, body))
}

async fn jobs(State(state): State<AppState>) -> Reply {
    forward(&state, reqwest::Method::GET, "/hub/jobs", None).await
}

async fn job(State(state): State<AppState>, Path(id): Path<String>) -> Reply {
    valid_id(&id)?;
    forward(
        &state,
        reqwest::Method::GET,
        &format!("/hub/jobs/{id}"),
        None,
    )
    .await
}

async fn cancel(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Reply {
    valid_id(&id)?;
    let (status, body) = forward(
        &state,
        reqwest::Method::DELETE,
        &format!("/hub/jobs/{id}"),
        None,
    )
    .await?;
    audit(&state, &actor, "model.cancel", &id, "", status);
    Ok((status, body))
}

async fn remove(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Reply {
    valid_id(&id)?;
    let (status, body) = forward(
        &state,
        reqwest::Method::DELETE,
        &format!("/hub/models/{id}"),
        None,
    )
    .await?;
    let freed = body
        .0
        .get("freed_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    audit(
        &state,
        &actor,
        "model.delete",
        &id,
        &format!("{freed} bytes freed"),
        status,
    );
    Ok((status, body))
}

async fn policy(State(state): State<AppState>) -> Reply {
    let (status, Json(body)) = forward(&state, reqwest::Method::GET, "/hub/status", None).await?;
    Ok((
        status,
        Json(body.get("policy").cloned().unwrap_or(Value::Null)),
    ))
}

#[derive(Deserialize)]
struct PolicyRequest {
    offline: bool,
}

async fn set_policy(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(request): Json<PolicyRequest>,
) -> Reply {
    let (status, body) = forward(
        &state,
        reqwest::Method::POST,
        "/hub/policy",
        Some(json!({ "offline": request.offline })),
    )
    .await?;
    let action = if request.offline {
        "network.offline"
    } else {
        "network.online"
    };
    audit(&state, &actor, action, "policy", "", status);
    if status.is_success() {
        state.bus.publish(notevoice_core::events::Event::new(
            "network.policy",
            "policy",
            if request.offline { "offline" } else { "online" },
            "",
        ));
    }
    Ok((status, body))
}

async fn packs(State(state): State<AppState>) -> Reply {
    forward(&state, reqwest::Method::GET, "/hub/packs", None).await
}

#[derive(Deserialize)]
struct ExportRequest {
    ids: Vec<String>,
}

async fn export(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(request): Json<ExportRequest>,
) -> Reply {
    if request.ids.is_empty() || request.ids.len() > 64 {
        return Err(ApiError::bad_request("choose between 1 and 64 models"));
    }
    for id in &request.ids {
        valid_id(id)?;
    }
    let (status, body) = forward(
        &state,
        reqwest::Method::POST,
        "/hub/packs/export",
        Some(json!({ "ids": request.ids })),
    )
    .await?;
    audit(
        &state,
        &actor,
        "model.pack.export",
        &request.ids.join(","),
        "",
        status,
    );
    Ok((status, body))
}

#[derive(Deserialize)]
struct PathRequest {
    path: String,
    #[serde(default)]
    apply: bool,
}

fn valid_local_path(path: &str) -> ApiResult<()> {
    if path.trim().is_empty() || path.len() > 1024 || path.contains('\0') {
        return Err(ApiError::bad_request(
            "a local file or folder path is required",
        ));
    }
    Ok(())
}

async fn import(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(request): Json<PathRequest>,
) -> Reply {
    valid_local_path(&request.path)?;
    let (status, body) = forward(
        &state,
        reqwest::Method::POST,
        "/hub/packs/import",
        Some(json!({ "path": request.path })),
    )
    .await?;
    audit(
        &state,
        &actor,
        "model.pack.import",
        &request.path,
        "",
        status,
    );
    Ok((status, body))
}

async fn scan(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(request): Json<PathRequest>,
) -> Reply {
    valid_local_path(&request.path)?;
    let (status, body) = forward(
        &state,
        reqwest::Method::POST,
        "/hub/scan",
        Some(json!({ "path": request.path, "apply": request.apply })),
    )
    .await?;
    if request.apply {
        audit(
            &state,
            &actor,
            "model.scan.import",
            &request.path,
            "",
            status,
        );
    }
    Ok((status, body))
}

/// Streams an exported `.nvpack` from `<data_dir>/hub/packs` (name only, no paths).
async fn download_pack(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> ApiResult<Response> {
    let ok = name.ends_with(".nvpack")
        && name.len() <= 200
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.');
    if !ok {
        return Err(ApiError::bad_request("invalid pack name"));
    }
    let folder = state.settings.data_dir.join("hub").join("packs");
    let path = folder.join(&name);
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| ApiError::not_found("pack"))?;
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let stream = tokio_util::io::ReaderStream::new(file);
    Response::builder()
        .header(header::CONTENT_TYPE, "application/x-tar")
        .header(header::CONTENT_LENGTH, size)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        )
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(Body::from_stream(stream))
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not stream the pack",
            )
        })
}

async fn llm(State(state): State<AppState>) -> Reply {
    forward(&state, reqwest::Method::GET, "/hub/llm", None).await
}

async fn llm_stop(State(state): State<AppState>, Extension(actor): Extension<Actor>) -> Reply {
    let (status, body) = forward(&state, reqwest::Method::POST, "/hub/llm/stop", None).await?;
    audit(&state, &actor, "llm.stop", "llama-server", "", status);
    Ok((status, body))
}

#[derive(Deserialize, Default)]
struct ReadinessQuery {
    #[serde(default)]
    engine: String,
}

async fn readiness(
    State(state): State<AppState>,
    Query(query): Query<ReadinessQuery>,
) -> ApiResult<Response> {
    let engine = if query.engine.is_empty() {
        state.settings.default_tts_engine.clone()
    } else {
        query.engine
    };
    match state
        .engine
        .call_json(
            reqwest::Method::GET,
            &format!("/readiness?engine={}", encode(&engine)),
            None,
        )
        .await
    {
        Ok(reply) if reply.status == 200 => Ok(Json(reply.body).into_response()),
        _ => Ok((
            StatusCode::OK,
            Json(json!({
                "engine_running": false,
                "all_ready": false,
                "capabilities": {},
                "detail": "The NoteVoice engine isn't running"
            })),
        )
            .into_response()),
    }
}

async fn design_points(State(state): State<AppState>) -> Reply {
    forward(
        &state,
        reqwest::Method::GET,
        "/voices/design/starting-points",
        None,
    )
    .await
}

async fn design_describe(State(state): State<AppState>, Json(body): Json<Value>) -> Reply {
    let description = body
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    forward(
        &state,
        reqwest::Method::POST,
        "/voices/design/describe",
        Some(json!({ "description": description })),
    )
    .await
}
