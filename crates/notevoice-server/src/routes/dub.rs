//! Dubbing projects (proxied to the engine's `/dub` pipeline).
//!
//! * `POST /dub/projects` — multipart upload of a video/audio file, streamed
//!   to disk chunk by chunk (never buffered in memory), then handed to the
//!   engine. Limit: `NOTEVOICE_MAX_DUB_UPLOAD_MB` (default 4096).
//! * `POST /dub/projects/from-path` — use a file already on the host
//!   (desktop use). Admin scope, because it reads a local path.
//! * Exports and takes are streamed from `<data_dir>/dubs/<id>/` by name only.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use notevoice_core::db::Owned;

const MEDIA_EXTENSIONS: [&str; 14] = [
    "mp4", "mov", "mkv", "webm", "avi", "m4v", "wav", "mp3", "m4a", "aac", "flac", "ogg", "opus",
    "wma",
];

fn upload_limit_bytes() -> usize {
    std::env::var("NOTEVOICE_MAX_DUB_UPLOAD_MB")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(4096)
        .saturating_mul(1024 * 1024)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/dub/languages", get(languages))
        .route(
            "/dub/projects",
            get(list).post(upload).layer(DefaultBodyLimit::max(
                upload_limit_bytes().saturating_add(1024 * 1024),
            )),
        )
        .route("/dub/projects/from-path", post(from_path))
        .route(
            "/dub/projects/:id",
            get(get_project).patch(update).delete(remove),
        )
        .route("/dub/projects/:id/lines/:line", patch(update_line))
        .route("/dub/projects/:id/lines/:line/shorten", post(shorten))
        .route("/dub/projects/:id/translate", post(translate))
        .route("/dub/projects/:id/paste", post(paste))
        .route("/dub/projects/:id/generate", post(generate))
        .route("/dub/projects/:id/export", post(export))
        .route("/dub/projects/:id/files/:name", get(download))
        .route("/dub/projects/:id/takes/:line", get(take))
        .route("/dub/jobs/:id", get(job))
}

type Reply = ApiResult<(StatusCode, Json<Value>)>;

fn valid_project(id: &str) -> ApiResult<()> {
    if id.len() == 12 && id.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(ApiError::bad_request("invalid project id"))
    }
}

fn valid_token(value: &str) -> ApiResult<()> {
    if !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        Ok(())
    } else {
        Err(ApiError::bad_request("invalid id"))
    }
}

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
            ApiError::unavailable("the inference engine is unreachable", format!("{error:#}"))
        })?;
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
    if status.is_server_error() && status != StatusCode::SERVICE_UNAVAILABLE {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "the inference engine failed",
        ));
    }
    let mut body = reply.body;
    if !status.is_success() {
        if let Some(detail) = body.get("detail").cloned() {
            body = json!({ "error": detail.as_str().map(str::to_string).unwrap_or_else(|| detail.to_string()) });
        }
    }
    Ok((status, Json(body)))
}

fn with_llm(state: &AppState, mut body: Value) -> Value {
    let provider = body
        .get("provider")
        .and_then(Value::as_str)
        .map(str::to_string);
    let choice = crate::llm_settings::resolve(state, provider.as_deref(), None);
    body["provider"] = json!(choice.provider);
    body["api_key"] = json!(choice.api_key);
    body["base_url"] = json!(choice.base_url);
    body
}

async fn languages(State(state): State<AppState>) -> Reply {
    forward(&state, reqwest::Method::GET, "/dub/languages", None).await
}

async fn list(State(state): State<AppState>, Extension(caller): Extension<Caller>) -> Reply {
    let (status, mut reply) = forward(&state, reqwest::Method::GET, "/dub/projects", None).await?;
    if let Some(mine) = caller.filter(&state) {
        let allowed = state.db.dub_projects_for(mine)?;
        let visible = |id: Option<&str>| id.is_some_and(|id| allowed.iter().any(|a| a == id));
        if let Some(projects) = reply.0.get_mut("projects").and_then(Value::as_array_mut) {
            projects.retain(|p| visible(p["id"].as_str()));
        }
        if let Some(jobs) = reply.0.get_mut("jobs").and_then(Value::as_array_mut) {
            jobs.retain(|j| visible(j["project_id"].as_str()));
        }
    }
    Ok((status, reply))
}

/// Streams the upload to `<data_dir>/dubs/uploads/` and starts the project.
async fn upload(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Extension(actor): Extension<Actor>,
    mut multipart: Multipart,
) -> Reply {
    let folder = state.settings.data_dir.join("dubs").join("uploads");
    tokio::fs::create_dir_all(&folder).await?;
    let limit = upload_limit_bytes();
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut stored: Option<std::path::PathBuf> = None;
    let mut original = String::new();

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(format!("multipart: {error}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        if let Some(filename) = field.file_name().map(str::to_string) {
            let extension = std::path::Path::new(&filename)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !MEDIA_EXTENSIONS.contains(&extension.as_str()) {
                return Err(ApiError::bad_request(format!(
                    "unsupported file type '.{extension}' (video or audio expected)"
                )));
            }
            let path = folder.join(format!("{}.{extension}", uuid::Uuid::new_v4().simple()));
            let mut file = tokio::fs::File::create(&path).await?;
            let mut written = 0usize;
            loop {
                let chunk = match field.chunk().await {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(error) => {
                        let _ = tokio::fs::remove_file(&path).await;
                        return Err(ApiError::bad_request(format!(
                            "upload interrupted: {error}"
                        )));
                    }
                };
                written += chunk.len();
                if written > limit {
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(ApiError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!(
                            "upload exceeds the {} MB dubbing limit",
                            limit / (1024 * 1024)
                        ),
                    ));
                }
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            original = filename;
            stored = Some(path);
        } else {
            let value = field.text().await.unwrap_or_default();
            if value.len() <= 4096 {
                fields.insert(name, value);
            }
        }
    }
    let path = stored.ok_or_else(|| ApiError::bad_request("a video or audio file is required"))?;
    let title = fields
        .get("title")
        .cloned()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            original
                .rsplit_once('.')
                .map(|(stem, _)| stem.to_string())
                .unwrap_or(original.clone())
        });
    let body = json!({
        "source_path": path.to_string_lossy(),
        "title": title,
        "target_language": fields.get("target_language").cloned().unwrap_or_default(),
        "source_language": fields.get("source_language").cloned().unwrap_or_else(|| "auto".into()),
        "voice_mode": fields.get("voice_mode").cloned().unwrap_or_else(|| "clone".into()),
        "engine": fields.get("engine").cloned().unwrap_or_default(),
        "voice": fields.get("voice").cloned().unwrap_or_default(),
        "mix": fields.get("mix").cloned().unwrap_or_else(|| "voiceover".into()),
        "consent": fields.get("consent").map(|v| v == "true").unwrap_or(false),
        "glossary": fields.get("glossary").cloned().unwrap_or_default(),
    });
    let (status, reply) =
        forward(&state, reqwest::Method::POST, "/dub/projects", Some(body)).await?;
    if status.is_success() {
        let id = reply
            .0
            .pointer("/project/id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let _ = state.db.set_owner(Owned::DubProject, &id, &caller.owner);
        let _ = state.db.add_audit(&actor.0, "dub.create", &id, &original);
    } else {
        let _ = tokio::fs::remove_file(&path).await;
    }
    Ok((status, reply))
}

async fn from_path(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Extension(actor): Extension<Actor>,
    Json(body): Json<Value>,
) -> Reply {
    let path = body
        .get("source_path")
        .and_then(Value::as_str)
        .unwrap_or("");
    if path.is_empty() || path.len() > 1024 || path.contains('\0') {
        return Err(ApiError::bad_request("source_path is required"));
    }
    let (status, reply) = forward(
        &state,
        reqwest::Method::POST,
        "/dub/projects",
        Some(body.clone()),
    )
    .await?;
    if status.is_success() {
        let id = reply
            .0
            .pointer("/project/id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let _ = state.db.set_owner(Owned::DubProject, &id, &caller.owner);
        let _ = state.db.add_audit(&actor.0, "dub.create", &id, path);
    }
    Ok((status, reply))
}

async fn get_project(State(state): State<AppState>, Path(id): Path<String>) -> Reply {
    valid_project(&id)?;
    forward(
        &state,
        reqwest::Method::GET,
        &format!("/dub/projects/{id}"),
        None,
    )
    .await
}

async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Reply {
    valid_project(&id)?;
    forward(
        &state,
        reqwest::Method::PATCH,
        &format!("/dub/projects/{id}"),
        Some(body),
    )
    .await
}

async fn remove(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> Reply {
    valid_project(&id)?;
    let (status, reply) = forward(
        &state,
        reqwest::Method::DELETE,
        &format!("/dub/projects/{id}"),
        None,
    )
    .await?;
    if status.is_success() {
        let _ = state.db.forget_dub_project(&id);
        let _ = state.db.add_audit(&actor.0, "dub.delete", &id, "");
    }
    Ok((status, reply))
}

async fn update_line(
    State(state): State<AppState>,
    Path((id, line)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Reply {
    valid_project(&id)?;
    valid_token(&line)?;
    forward(
        &state,
        reqwest::Method::PATCH,
        &format!("/dub/projects/{id}/lines/{line}"),
        Some(body),
    )
    .await
}

async fn shorten(
    State(state): State<AppState>,
    Path((id, line)): Path<(String, String)>,
    body: Option<Json<Value>>,
) -> Reply {
    valid_project(&id)?;
    valid_token(&line)?;
    let body = with_llm(&state, body.map(|Json(v)| v).unwrap_or_else(|| json!({})));
    forward(
        &state,
        reqwest::Method::POST,
        &format!("/dub/projects/{id}/lines/{line}/shorten"),
        Some(body),
    )
    .await
}

async fn translate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> Reply {
    valid_project(&id)?;
    let body = with_llm(&state, body.map(|Json(v)| v).unwrap_or_else(|| json!({})));
    forward(
        &state,
        reqwest::Method::POST,
        &format!("/dub/projects/{id}/translate"),
        Some(body),
    )
    .await
}

async fn paste(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Reply {
    valid_project(&id)?;
    forward(
        &state,
        reqwest::Method::POST,
        &format!("/dub/projects/{id}/paste"),
        Some(body),
    )
    .await
}

async fn generate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> Reply {
    valid_project(&id)?;
    let body = body.map(|Json(v)| v).unwrap_or_else(|| json!({}));
    forward(
        &state,
        reqwest::Method::POST,
        &format!("/dub/projects/{id}/generate"),
        Some(body),
    )
    .await
}

async fn export(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Reply {
    valid_project(&id)?;
    let format = body
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let (status, reply) = forward(
        &state,
        reqwest::Method::POST,
        &format!("/dub/projects/{id}/export"),
        Some(body),
    )
    .await?;
    if status.is_success() {
        let _ = state.db.add_audit(&actor.0, "dub.export", &id, &format);
    }
    Ok((status, reply))
}

async fn job(State(state): State<AppState>, Path(id): Path<String>) -> Reply {
    valid_token(&id)?;
    forward(
        &state,
        reqwest::Method::GET,
        &format!("/dub/jobs/{id}"),
        None,
    )
    .await
}

async fn stream_file(
    path: std::path::PathBuf,
    content_type: &str,
    disposition: &str,
    name: &str,
) -> ApiResult<Response> {
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| ApiError::not_found("file"))?;
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, size)
        .header(
            header::CONTENT_DISPOSITION,
            format!("{disposition}; filename=\"{name}\""),
        )
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(file)))
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not stream the file",
            )
        })
}

async fn download(
    State(state): State<AppState>,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult<Response> {
    valid_project(&id)?;
    let ok = name.len() <= 200
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !ok {
        return Err(ApiError::bad_request("invalid file name"));
    }
    let extension = name.rsplit('.').next().unwrap_or("");
    let content_type = match extension {
        "mp4" => "video/mp4",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "srt" => "application/x-subrip",
        "vtt" => "text/vtt",
        "txt" => "text/plain; charset=utf-8",
        _ => return Err(ApiError::bad_request("unknown export type")),
    };
    let path = state
        .settings
        .data_dir
        .join("dubs")
        .join(&id)
        .join("exports")
        .join(&name);
    stream_file(path, content_type, "attachment", &name).await
}

async fn take(
    State(state): State<AppState>,
    Path((id, line)): Path<(String, String)>,
) -> ApiResult<Response> {
    valid_project(&id)?;
    valid_token(&line)?;
    let name = format!("{line}.wav");
    let path = state
        .settings
        .data_dir
        .join("dubs")
        .join(&id)
        .join("takes")
        .join(&name);
    stream_file(path, "audio/wav", "inline", &name).await
}
