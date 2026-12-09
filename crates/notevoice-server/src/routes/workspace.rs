//! Meetily-parity workspace helpers: calendar import, meeting-app detection,
//! and a cross-meeting action-item tracker.
//!
//! * `POST /calendar/import` — an `.ics` upload (multipart `file`) or JSON
//!   `{ "ics": "..." }`; occurrences in the next 60 days are stored.
//! * `GET /calendar/upcoming?days=7` and `POST /calendar/:id/start`, which
//!   creates the meeting with the event's title and attendees.
//! * `GET /presence` — running meeting apps (Zoom, Teams, …) and whether
//!   they hold the microphone; only known meeting apps are ever reported.
//! * `GET /actions?status=open` and `PATCH /actions/:summary_id/:index`.

use axum::extract::{FromRequest, Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use notevoice_core::models::NewMeeting;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use notevoice_core::db::Owned;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/calendar/import", post(import))
        .route("/calendar/upcoming", get(upcoming))
        .route("/calendar", axum::routing::delete(clear))
        .route("/calendar/:id/start", post(start))
        .route("/presence", get(presence))
        .route("/actions", get(actions))
        .route("/actions/:summary/:index", patch(set_action))
}

const MAX_ICS: usize = 8 * 1024 * 1024;

async fn import(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Extension(actor): Extension<Actor>,
    request: axum::extract::Request,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let content_type = request
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (text, source) = if content_type.starts_with("multipart/") {
        let mut multipart = Multipart::from_request(request, &state)
            .await
            .map_err(|error| ApiError::bad_request(format!("multipart: {error}")))?;
        let mut found = None;
        while let Some(field) = multipart
            .next_field()
            .await
            .map_err(|error| ApiError::bad_request(format!("multipart: {error}")))?
        {
            let name = field.file_name().unwrap_or("calendar.ics").to_string();
            let bytes = field
                .bytes()
                .await
                .map_err(|error| ApiError::bad_request(format!("upload: {error}")))?;
            if bytes.len() > MAX_ICS {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "calendar file is larger than 8 MB",
                ));
            }
            found = Some((String::from_utf8_lossy(&bytes).to_string(), name));
        }
        found.ok_or_else(|| ApiError::bad_request("an .ics file is required"))?
    } else {
        let bytes = axum::body::to_bytes(request.into_body(), MAX_ICS)
            .await
            .map_err(|_| {
                ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "calendar is larger than 8 MB",
                )
            })?;
        let body: Value = serde_json::from_slice(&bytes)
            .map_err(|_| ApiError::bad_request("expected JSON { \"ics\": \"...\" }"))?;
        let ics = body
            .get("ics")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        (ics, "pasted".to_string())
    };
    if !text.contains("BEGIN:VCALENDAR") && !text.contains("BEGIN:VEVENT") {
        return Err(ApiError::bad_request(
            "this is not an iCalendar (.ics) file",
        ));
    }
    let now = Utc::now();
    let events =
        notevoice_core::calendar::parse(&text, now - Duration::days(1), now + Duration::days(60));
    let stored = state
        .db
        .upsert_calendar_events(&events, &source, &caller.owner)?;
    state.db.add_audit(
        &actor.0,
        "calendar.import",
        &source,
        &format!("{stored} event(s)"),
    )?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "imported": stored, "source": source })),
    ))
}

#[derive(Deserialize, Default)]
struct UpcomingQuery {
    days: Option<i64>,
}

async fn upcoming(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Query(query): Query<UpcomingQuery>,
) -> ApiResult<Json<Value>> {
    let now = Utc::now();
    let days = query.days.unwrap_or(7).clamp(1, 60);
    let events = state.db.calendar_between(
        &(now - Duration::minutes(30)).to_rfc3339(),
        &(now + Duration::days(days)).to_rfc3339(),
        200,
        caller.filter(&state),
    )?;
    Ok(Json(json!({ "events": events, "now": now.to_rfc3339() })))
}

async fn clear(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Extension(actor): Extension<Actor>,
) -> ApiResult<Json<Value>> {
    // With isolation on, users clear only their own imports.
    let removed = state.db.clear_calendar(caller.filter(&state))?;
    state.db.add_audit(
        &actor.0,
        "calendar.clear",
        "calendar",
        &format!("{removed} event(s)"),
    )?;
    Ok(Json(json!({ "removed": removed })))
}

async fn start(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let event = state
        .db
        .get_calendar_event(&id)?
        .ok_or_else(|| ApiError::not_found("calendar event"))?;
    if let Some(existing) = event.get("meeting_id").and_then(Value::as_str) {
        if let Some(meeting) = state.db.get_meeting(existing)? {
            return Ok((
                StatusCode::OK,
                Json(json!({ "meeting": meeting, "existing": true })),
            ));
        }
    }
    let participants: Vec<String> = event
        .get("attendees")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut notes = String::new();
    if let Some(url) = event
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
    {
        notes.push_str(&format!("Join link: {url}\n"));
    }
    if let Some(organizer) = event
        .get("organizer")
        .and_then(Value::as_str)
        .filter(|o| !o.is_empty())
    {
        notes.push_str(&format!("Organizer: {organizer}\n"));
    }
    if let Some(description) = event
        .get("description")
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty())
    {
        notes.push_str(&format!(
            "\n{}",
            description.chars().take(2000).collect::<String>()
        ));
    }
    let meeting = state.db.create_meeting(&NewMeeting {
        title: event
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Meeting")
            .to_string(),
        platform: Some("calendar".into()),
        language: None,
        started_at: None,
        participants,
        notes: Some(notes),
    })?;
    state
        .db
        .set_owner(Owned::Meeting, &meeting.id, &caller.owner)?;
    state.db.link_calendar_event(&id, &meeting.id)?;
    state
        .db
        .add_audit(&actor.0, "meeting.create", &meeting.id, "from calendar")?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "meeting": meeting, "existing": false })),
    ))
}

async fn presence() -> ApiResult<Json<Value>> {
    let apps = tokio::task::spawn_blocking(notevoice_core::presence::detect)
        .await
        .unwrap_or_default();
    let in_call = apps.iter().any(|app| app.mic_active == Some(true));
    Ok(Json(json!({ "apps": apps, "in_call": in_call })))
}

#[derive(Deserialize, Default)]
struct ActionQuery {
    status: Option<String>,
    limit: Option<i64>,
}

async fn actions(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Query(query): Query<ActionQuery>,
) -> ApiResult<Json<Value>> {
    let status = query
        .status
        .as_deref()
        .filter(|s| !s.is_empty() && *s != "all");
    let items = state
        .db
        .list_actions(status, query.limit.unwrap_or(500), caller.filter(&state))?;
    let open = items.iter().filter(|i| i["status"] == "open").count();
    Ok(Json(json!({ "actions": items, "open": open })))
}

#[derive(Deserialize)]
struct ActionPatch {
    status: String,
}

async fn set_action(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path((summary, index)): Path<(String, i64)>,
    Json(patch): Json<ActionPatch>,
) -> ApiResult<Json<Value>> {
    if !matches!(patch.status.as_str(), "open" | "done" | "dropped") {
        return Err(ApiError::bad_request(
            "status must be open, done or dropped",
        ));
    }
    if !state.db.set_action_status(&summary, index, &patch.status)? {
        return Err(ApiError::not_found("action item"));
    }
    state.db.add_audit(
        &actor.0,
        "action.update",
        &summary,
        &format!("#{index} → {}", patch.status),
    )?;
    Ok(Json(
        json!({ "summary_id": summary, "index": index, "status": patch.status }),
    ))
}
