//! Health, system information, settings, audit trail, API keys, search, SSE.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Json};
use axum::routing::get;
use axum::{Extension, Router};
use futures::stream::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::BroadcastStream;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use notevoice_core::db::Owned;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/system/info", get(system_info))
        .route("/system/engines", get(engine_catalog))
        .route("/stats", get(stats))
        .route("/metrics", get(metrics))
        .route("/search", get(search))
        .route("/settings", get(get_settings).patch(update_settings))
        .route("/audit", get(list_audit))
        .route("/keys", get(list_keys).post(create_key))
        .route("/keys/:id", axum::routing::delete(delete_key))
        .route("/events", get(events))
}

#[derive(Deserialize)]
pub struct HealthQuery {
    deep: Option<bool>,
}

pub async fn healthz(
    State(state): State<AppState>,
    Query(params): Query<HealthQuery>,
) -> (StatusCode, Json<Value>) {
    // A liveness probe must fail when the database is unusable: reporting a
    // healthy process in front of a broken store hides real outages.
    let database_ok = state.db.stats().is_ok();
    let schema_version = state.db.schema_version().ok();
    let draining = state.draining.load(std::sync::atomic::Ordering::Relaxed);
    let engine = if params.deep.unwrap_or(false) {
        match tokio::time::timeout(Duration::from_secs(3), state.engine.health()).await {
            Ok(Ok(value)) => json!({ "reachable": true, "detail": value }),
            Ok(Err(error)) => json!({ "reachable": false, "error": error.to_string() }),
            Err(_) => json!({ "reachable": false, "error": "timed out" }),
        }
    } else {
        json!({ "checked": false })
    };

    // A draining process is alive but must not receive new traffic, so the
    // probe fails the way an orchestrator expects.
    let status = if !database_ok {
        "degraded"
    } else if draining {
        "draining"
    } else {
        "ok"
    };
    let code = if database_ok && !draining {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (
        code,
        Json(json!({
            "status": status,
            "service": "notevoice-gateway",
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_seconds": state.started.elapsed().as_secs(),
            "database": { "ok": database_ok },
            "schema_version": schema_version,
            "draining": draining,
            "engine": engine,
            // Unauthenticated probe: no filesystem paths here, they live on
            // the authenticated /system/info response.
            "privacy": {
                "telemetry": state.settings.telemetry,
                "network_egress": "none",
            }
        })),
    )
}

async fn system_info(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let mut stats = state.db.stats()?;
    stats.audio_bytes = dir_size(&state.settings.audio_dir());
    Ok(Json(json!({
        "service": "notevoice.ai",
        "version": env!("CARGO_PKG_VERSION"),
        "edition": "community",
        "bind": state.settings.bind,
        "data_dir": state.settings.data_dir,
        "require_auth": state.settings.require_auth,
        "telemetry": state.settings.telemetry,
        "retention_days": state.settings.retention_days,
        "request_timeout_secs": state.settings.request_timeout_secs,
        "schema_version": state.db.schema_version().ok(),
        "defaults": {
            "tts_engine": state.settings.default_tts_engine,
            "stt_model": state.settings.default_stt_model,
            "summary_provider": state.settings.default_summary_provider,
            "summary_providers": ["auto", "local", "llamacpp", "ollama", "openai-compatible",
                                  "anthropic", "openai", "groq", "openrouter"],
        },
        "max_upload_mb": state.settings.max_upload_mb,
        "stats": stats,
        "export_formats": notevoice_core::export::supported(),
        "mcp_endpoint": "/mcp",
        "native_audio": {
            "engine": "libnotevoice_audio (C++)",
            "features": ["resample", "vad", "dual-stream ducking", "wav i/o"]
        }
    })))
}

fn dir_size(path: &std::path::Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total += meta.len();
                } else if meta.is_dir() {
                    total += dir_size(&entry.path());
                }
            }
        }
    }
    total
}

async fn engine_catalog(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let catalog = state
        .engine
        .engines()
        .await
        .unwrap_or_else(|error| json!({ "error": error.to_string(), "available": false }));
    Ok(Json(catalog))
}

async fn stats(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let mut stats = state.db.stats()?;
    stats.audio_bytes = dir_size(&state.settings.audio_dir());
    Ok(Json(serde_json::to_value(stats)?))
}

/// Prometheus scrape target. Authenticated like every other API route (a
/// `read` key is enough), so an exposed gateway never leaks load to strangers.
async fn metrics(State(state): State<AppState>) -> ApiResult<impl IntoResponse> {
    let mut stats = state.db.stats()?;
    stats.audio_bytes = dir_size(&state.settings.audio_dir());
    let body = state
        .metrics
        .render(state.started.elapsed().as_secs(), &stats);
    Ok((
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    ))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<i64>,
}

async fn search(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Query(params): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    let hits = state
        .db
        .search(&params.q, params.limit.unwrap_or(25), caller.filter(&state))?;
    Ok(Json(json!({ "query": params.q, "hits": hits })))
}

async fn get_settings(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(Value::Object(masked_settings(&state)?)))
}

/// All settings with secret values (cloud API keys, webhook secrets) masked.
fn masked_settings(state: &AppState) -> ApiResult<serde_json::Map<String, Value>> {
    let mut values = state.db.all_settings()?;
    for (key, value) in values.iter_mut() {
        if notevoice_core::security::is_secret_setting(key) {
            if let Some(text) = value.as_str() {
                *value = Value::String(notevoice_core::security::mask_secret(text));
            }
        }
    }
    Ok(values)
}

#[derive(Deserialize)]
struct SettingsPatch {
    values: std::collections::HashMap<String, String>,
}

async fn update_settings(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(patch): Json<SettingsPatch>,
) -> ApiResult<Json<Value>> {
    if patch.values.len() > 100 {
        return Err(ApiError::bad_request(
            "at most 100 settings may be updated at once",
        ));
    }
    for (key, value) in &patch.values {
        let key = key.trim();
        if key.is_empty() || key.len() > 64 {
            return Err(ApiError::bad_request("invalid setting key"));
        }
        if value.len() > 8192 {
            return Err(ApiError::bad_request(format!(
                "setting '{key}' exceeds the 8 KB value limit"
            )));
        }
        // A masked value sent back unchanged means "keep the stored secret".
        if notevoice_core::security::is_secret_setting(key) && value.starts_with("••••") {
            continue;
        }
        state.db.set_setting(key, value)?;
    }
    state.db.add_audit(
        &actor.0,
        "settings.update",
        "settings",
        &format!("{} key(s)", patch.values.len()),
    )?;
    Ok(Json(Value::Object(masked_settings(&state)?)))
}

async fn list_audit(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "entries": state.db.list_audit(200)? })))
}

async fn list_keys(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "keys": state.db.list_api_keys()? })))
}

#[derive(Deserialize)]
struct NewKey {
    name: String,
    #[serde(default)]
    scopes: Vec<String>,
}

async fn create_key(
    State(state): State<AppState>,
    Json(payload): Json<NewKey>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if payload.name.trim().is_empty() {
        return Err(ApiError::bad_request("key name is required"));
    }
    notevoice_core::security::validate_scopes(&payload.scopes).map_err(ApiError::bad_request)?;
    let (record, secret) = state.db.add_api_key(payload.name.trim(), &payload.scopes)?;
    state
        .db
        .add_audit("admin", "key.create", &record.id, &record.name)?;
    // The plaintext key is returned exactly once, never stored or logged.
    Ok((
        StatusCode::CREATED,
        Json(json!({ "key": record, "secret": secret })),
    ))
}

async fn delete_key(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    // Deleting the only key would lock every client (including this one) out
    // of a gateway that requires authentication.
    if state.settings.require_auth && state.db.api_key_count()? <= 1 {
        return Err(ApiError::conflict(
            "cannot delete the last API key while NOTEVOICE_REQUIRE_AUTH is on",
        ));
    }
    if !state.db.delete_api_key(&id)? {
        return Err(ApiError::not_found("key"));
    }
    state.db.add_audit("admin", "key.delete", &id, "")?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

async fn events(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
) -> Sse<impl futures::Stream<Item = Result<SseEvent, Infallible>>> {
    let receiver = state.bus.subscribe();
    let mine = caller.filter(&state).map(str::to_string);
    let db = state.db.clone();
    let stream = BroadcastStream::new(receiver).filter_map(move |message| {
        let mine = mine.clone();
        let db = db.clone();
        async move {
            match message {
                // With isolation on, a user only hears about their own generations.
                Ok(event)
                    if mine.as_deref().is_some_and(|mine| {
                        event.kind == "generation"
                            && db
                                .owner_of(Owned::Generation, &event.id)
                                .ok()
                                .flatten()
                                .is_none_or(|owner| owner != mine)
                    }) =>
                {
                    None
                }
                Ok(event) => {
                    let payload = serde_json::to_string(&event).unwrap_or_default();
                    Some(Ok(SseEvent::default().event(event.kind).data(payload)))
                }
                Err(_) => None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
}
