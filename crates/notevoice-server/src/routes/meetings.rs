//! Meetings, live transcript segments, summaries and exports.

use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use notevoice_core::export::{self, ExportBundle};
use notevoice_core::models::*;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::routes::{attachment_response, collect_multipart, safe_filename, timestamp};
use crate::state::AppState;
use notevoice_core::db::Owned;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/meetings", get(list_meetings).post(create_meeting))
        .route(
            "/meetings/:id",
            get(get_meeting)
                .patch(update_meeting)
                .delete(delete_meeting),
        )
        .route(
            "/meetings/:id/segments",
            get(list_segments).post(add_segment),
        )
        .route(
            "/segments/:id",
            patch(update_segment).delete(delete_segment),
        )
        .route("/meetings/:id/transcribe", post(transcribe_meeting))
        .route("/meetings/:id/summarize", post(summarize_meeting))
        .route("/meetings/:id/summaries", get(list_summaries))
        .route("/meetings/:id/speakers", post(set_speakers))
        .route("/meetings/:id/speakers/rename", post(rename_speaker))
        .route("/meetings/:id/export", get(export_meeting))
        .route("/meetings/:id/redact", post(redact_meeting))
        .route("/meetings/:id/translate", post(translate_meeting))
        .route("/redact", post(redact_text))
}

#[derive(Deserialize)]
pub struct ListQuery {
    query: Option<String>,
    limit: Option<i64>,
}

async fn list_meetings(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Query(params): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let meetings = state.db.list_meetings(
        params.query.as_deref(),
        params.limit.unwrap_or(100),
        caller.filter(&state),
    )?;
    Ok(Json(
        json!({ "meetings": meetings, "count": meetings.len() }),
    ))
}

async fn create_meeting(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Extension(caller): Extension<Caller>,
    Json(payload): Json<NewMeeting>,
) -> ApiResult<(StatusCode, Json<Meeting>)> {
    let meeting = state.db.create_meeting(&payload)?;
    state
        .db
        .set_owner(Owned::Meeting, &meeting.id, &caller.owner)?;
    state
        .db
        .add_audit(&actor.0, "meeting.create", &meeting.id, &meeting.title)?;
    Ok((StatusCode::CREATED, Json(meeting)))
}

async fn get_meeting(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let meeting = state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;
    let segments = state.db.list_segments(&id)?;
    let speakers = state.db.list_speakers(&id)?;
    let summaries = state.db.list_summaries(&id)?;
    Ok(Json(json!({
        "meeting": meeting,
        "segments": segments,
        "speakers": speakers,
        "summaries": summaries,
    })))
}

async fn update_meeting(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<MeetingUpdate>,
) -> ApiResult<Json<Meeting>> {
    state
        .db
        .update_meeting(&id, &patch)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("meeting"))
}

async fn delete_meeting(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !state.db.delete_meeting(&id)? {
        return Err(ApiError::not_found("meeting"));
    }
    state.db.add_audit(&actor.0, "meeting.delete", &id, "")?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

async fn list_segments(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let segments = state.db.list_segments(&id)?;
    Ok(Json(json!({ "segments": segments })))
}

async fn add_segment(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<NewSegment>,
) -> ApiResult<(StatusCode, Json<Segment>)> {
    if payload.text.trim().is_empty() {
        return Err(ApiError::bad_request("segment text is required"));
    }
    state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;
    let segment = state.db.add_segment(&id, &payload)?;
    Ok((StatusCode::CREATED, Json(segment)))
}

#[derive(Deserialize)]
struct SegmentPatch {
    text: Option<String>,
    speaker: Option<String>,
}

async fn update_segment(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<SegmentPatch>,
) -> ApiResult<Json<Value>> {
    let updated = state
        .db
        .update_segment(&id, patch.text.as_deref(), patch.speaker.as_deref())?;
    if !updated {
        return Err(ApiError::not_found("segment"));
    }
    Ok(Json(json!({ "updated": true, "id": id })))
}

async fn delete_segment(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if !state.db.delete_segment(&id)? {
        return Err(ApiError::not_found("segment"));
    }
    Ok(Json(json!({ "deleted": true, "id": id })))
}

async fn transcribe_meeting(
    State(state): State<AppState>,
    Path(id): Path<String>,
    multipart: Multipart,
) -> ApiResult<Json<Value>> {
    state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;

    let (file, fields) =
        collect_multipart(multipart, state.settings.max_upload_mb * 1024 * 1024).await?;
    let (filename, bytes) = file.ok_or_else(|| ApiError::bad_request("audio file is required"))?;
    // Imports may be mp3/m4a/webm/mp4: normalise to 16 kHz WAV first (needs ffmpeg).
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
    let diarize = fields.get("diarize").map(|v| v == "true").unwrap_or(true);

    // Persist the upload first so the engine can take ownership of the buffer:
    // cloning a 512 MB recording just to keep a copy would double peak memory.
    std::fs::create_dir_all(state.settings.recordings_dir())?;
    let path = state.settings.recordings_dir().join(format!("{id}.wav"));
    std::fs::write(&path, &bytes)?;

    let started = std::time::Instant::now();
    let result = state
        .engine
        .transcribe(bytes, &filename, &model, &language, diarize)
        .await?;

    let mut created = Vec::new();
    for (index, segment) in result.segments.iter().enumerate() {
        let speaker = if segment.speaker.trim().is_empty() {
            "Speaker 1".to_string()
        } else {
            segment.speaker.clone()
        };
        let new_segment = NewSegment {
            start_ms: segment.start_ms.max(0),
            end_ms: segment.end_ms.max(segment.start_ms),
            speaker: Some(speaker),
            text: segment.text.clone(),
            confidence: 0.9,
            source: Some("upload".into()),
        };
        created.push(state.db.add_segment(&id, &new_segment)?);
        let _ = index;
    }

    let labels: Vec<String> = created
        .iter()
        .map(|s| s.speaker.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let speakers = state.db.replace_speakers(&id, &labels)?;

    state.db.add_audit(
        "engine",
        "meeting.transcribe",
        &id,
        &format!("{} segments via {model}", created.len()),
    )?;

    Ok(Json(json!({
        "meeting_id": id,
        "segments": created,
        "speakers": speakers,
        "audio_path": path,
        "model": result.model,
        "language": result.language,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    })))
}

#[derive(Deserialize)]
pub struct SummarizeRequest {
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

async fn summarize_meeting(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<SummarizeRequest>,
) -> ApiResult<(StatusCode, Json<Summary>)> {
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

    let template = request.template.unwrap_or_else(|| "standard".into());
    let custom_prompt = crate::llm_settings::custom_template(&state, &template);
    if template.starts_with("custom:") && custom_prompt.is_none() {
        return Err(ApiError::bad_request(format!(
            "unknown summary template '{template}'"
        )));
    }
    let choice = crate::llm_settings::resolve(
        &state,
        request.provider.as_deref(),
        request.model.as_deref(),
    );
    let response = state
        .engine
        .summarize(&notevoice_core::engine::SummaryRequest {
            transcript,
            template: if custom_prompt.is_some() {
                "standard".into()
            } else {
                template.clone()
            },
            provider: choice.provider,
            model: choice.model,
            title: meeting.title.clone(),
            language: meeting.language.clone(),
            custom_prompt: custom_prompt.unwrap_or_default(),
            api_key: choice.api_key,
            base_url: choice.base_url,
        })
        .await?;

    let summary = state.db.add_summary(
        &id,
        &template,
        &response.provider,
        &response.model,
        &response.content_md,
        &response.actions,
    )?;
    state
        .db
        .add_audit("engine", "meeting.summarize", &id, &template)?;
    // Webhook fan-out (best-effort; never fails this request).
    state
        .webhooks
        .fire(notevoice_core::webhooks::EVENT_MEETING_SUMMARIZED, &id);
    Ok((StatusCode::CREATED, Json(summary)))
}

async fn list_summaries(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "summaries": state.db.list_summaries(&id)? })))
}

#[derive(Deserialize)]
struct SpeakerPayload {
    labels: Vec<String>,
}

async fn set_speakers(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<SpeakerPayload>,
) -> ApiResult<Json<Value>> {
    let speakers = state.db.replace_speakers(&id, &payload.labels)?;
    Ok(Json(json!({ "speakers": speakers })))
}

#[derive(Deserialize)]
struct ExportQuery {
    format: Option<String>,
    /// Replace personal data and secrets with typed placeholders.
    #[serde(default)]
    redact: bool,
    /// Comma-separated kinds (email,phone,card,…); all when omitted.
    #[serde(default)]
    kinds: Option<String>,
}

fn parse_kinds(raw: Option<&str>) -> ApiResult<Vec<notevoice_core::redact::Kind>> {
    let mut kinds = Vec::new();
    for name in raw
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        kinds
            .push(notevoice_core::redact::Kind::parse(name).ok_or_else(|| {
                ApiError::bad_request(format!("unknown redaction kind '{name}'"))
            })?);
    }
    Ok(kinds)
}

/// Redacts segments and the summary; returns the cleaned copies and a report.
fn redact_bundle(
    segments: &[notevoice_core::models::Segment],
    summary: Option<&notevoice_core::models::Summary>,
    kinds: &[notevoice_core::redact::Kind],
) -> (
    Vec<notevoice_core::models::Segment>,
    Option<notevoice_core::models::Summary>,
    notevoice_core::redact::Report,
    usize,
) {
    use notevoice_core::redact::redact;
    let mut report = notevoice_core::redact::Report::default();
    let mut changed_lines = 0;
    let clean_segments = segments
        .iter()
        .map(|segment| {
            let (text, found) = redact(&segment.text, kinds);
            if found.total > 0 {
                changed_lines += 1;
            }
            report.merge(&found);
            notevoice_core::models::Segment {
                text,
                ..segment.clone()
            }
        })
        .collect();
    let clean_summary = summary.map(|summary| {
        let (content_md, found) = redact(&summary.content_md, kinds);
        report.merge(&found);
        let actions = summary
            .actions
            .iter()
            .map(|action| notevoice_core::models::ActionItem {
                owner: action.owner.clone(),
                task: redact(&action.task, kinds).0,
                due: action.due.clone(),
            })
            .collect();
        notevoice_core::models::Summary {
            content_md,
            actions,
            ..summary.clone()
        }
    });
    (clean_segments, clean_summary, report, changed_lines)
}

async fn export_meeting(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<ExportQuery>,
) -> ApiResult<axum::response::Response> {
    let meeting = state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;
    let segments = state.db.list_segments(&id)?;
    let speakers = state.db.list_speakers(&id)?;
    let summaries = state.db.list_summaries(&id)?;
    let format = params.format.unwrap_or_else(|| "md".into());
    let (segments, summary) = if params.redact {
        let kinds = parse_kinds(params.kinds.as_deref())?;
        let (segments, summary, _, _) = redact_bundle(&segments, summaries.first(), &kinds);
        (segments, summary)
    } else {
        (segments, summaries.first().cloned())
    };

    let bundle = ExportBundle {
        meeting: &meeting,
        segments: &segments,
        speakers: &speakers,
        summary: summary.as_ref(),
    };
    let (body, extension) = export::render(&bundle, &format)
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let content_type = match extension.as_str() {
        "md" => "text/markdown; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "json" => "application/json",
        "srt" => "application/x-subrip; charset=utf-8",
        "vtt" => "text/vtt; charset=utf-8",
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        _ => "text/plain; charset=utf-8",
    };
    let filename = format!("{}.{extension}", safe_filename(&meeting.title));
    Ok(attachment_response(body, content_type, &filename))
}

#[derive(Deserialize, Default)]
struct RedactRequest {
    #[serde(default)]
    apply: bool,
    #[serde(default)]
    kinds: Vec<String>,
    #[serde(default)]
    text: Option<String>,
}

fn kinds_from(list: &[String]) -> ApiResult<Vec<notevoice_core::redact::Kind>> {
    parse_kinds(Some(&list.join(",")))
}

/// Preview (default) or apply redaction to a meeting's transcript and summary.
async fn redact_meeting(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
    Json(request): Json<RedactRequest>,
) -> ApiResult<Json<Value>> {
    state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;
    let kinds = kinds_from(&request.kinds)?;
    let segments = state.db.list_segments(&id)?;
    let summaries = state.db.list_summaries(&id)?;
    let (clean, summary, report, changed_lines) =
        redact_bundle(&segments, summaries.first(), &kinds);
    if request.apply {
        for (before, after) in segments.iter().zip(&clean) {
            if before.text != after.text {
                state
                    .db
                    .update_segment(&after.id, Some(&after.text), None)?;
            }
        }
        // Older summaries are redacted too, not just the newest one.
        for old in &summaries {
            let (_, cleaned, _, _) = redact_bundle(&[], Some(old), &kinds);
            if let Some(cleaned) = cleaned {
                if cleaned.content_md != old.content_md
                    || cleaned
                        .actions
                        .iter()
                        .zip(&old.actions)
                        .any(|(a, b)| a.task != b.task)
                {
                    state.db.update_summary_content(
                        &old.id,
                        &cleaned.content_md,
                        &cleaned.actions,
                    )?;
                }
            }
        }
        state.db.add_audit(
            &actor.0,
            "meeting.redact",
            &id,
            &format!("{} item(s) in {changed_lines} line(s)", report.total),
        )?;
    }
    let preview: Vec<Value> = segments
        .iter()
        .zip(&clean)
        .filter(|(before, after)| before.text != after.text)
        .take(20)
        .map(|(_, after)| json!({ "segment_id": after.id, "start_ms": after.start_ms, "text": after.text }))
        .collect();
    Ok(Json(json!({
        "applied": request.apply,
        "report": report,
        "changed_lines": changed_lines,
        "summary_changed": summary.map(|s| Some(&s.content_md) != summaries.first().map(|f| &f.content_md)).unwrap_or(false),
        "preview": preview,
    })))
}

async fn redact_text(Json(request): Json<RedactRequest>) -> ApiResult<Json<Value>> {
    let text = request.text.unwrap_or_default();
    if text.len() > 2_000_000 {
        return Err(ApiError::bad_request("text is larger than 2 MB"));
    }
    let kinds = kinds_from(&request.kinds)?;
    let (clean, report) = notevoice_core::redact::redact(&text, &kinds);
    Ok(Json(json!({ "text": clean, "report": report })))
}

#[derive(Deserialize)]
struct TranslateRequest {
    target: String,
    #[serde(default)]
    provider: Option<String>,
}

/// Translates a meeting transcript line by line with the configured LLM.
async fn translate_meeting(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
    Json(request): Json<TranslateRequest>,
) -> ApiResult<Json<Value>> {
    let meeting = state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;
    let target = request.target.trim();
    if target.is_empty() || target.len() > 40 {
        return Err(ApiError::bad_request("target language is required"));
    }
    let segments = state.db.list_segments(&id)?;
    if segments.is_empty() {
        return Err(ApiError::bad_request("meeting has no transcript yet"));
    }
    let choice = crate::llm_settings::resolve(&state, request.provider.as_deref(), None);
    let mut lines = Vec::with_capacity(segments.len());
    for batch in segments.chunks(40) {
        let reply = state
            .engine
            .call_json(
                reqwest::Method::POST,
                "/llm/translate",
                Some(&json!({
                    "lines": batch.iter().map(|s| s.text.clone()).collect::<Vec<_>>(),
                    "target": target,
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
        let translated = reply
            .body
            .get("lines")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (segment, text) in batch.iter().zip(translated) {
            lines.push(json!({
                "start_ms": segment.start_ms,
                "end_ms": segment.end_ms,
                "speaker": segment.speaker,
                "source": segment.text,
                "text": text.as_str().unwrap_or(""),
            }));
        }
    }
    state
        .db
        .add_audit(&actor.0, "meeting.translate", &id, target)?;
    Ok(Json(
        json!({ "meeting_id": id, "title": meeting.title, "target": target, "lines": lines }),
    ))
}

#[derive(Deserialize)]
struct RenameSpeaker {
    from: String,
    to: String,
}

async fn rename_speaker(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
    Json(request): Json<RenameSpeaker>,
) -> ApiResult<Json<Value>> {
    let to = request.to.trim();
    if to.is_empty() || to.chars().count() > 60 {
        return Err(ApiError::bad_request(
            "the new name must be 1–60 characters",
        ));
    }
    state
        .db
        .get_meeting(&id)?
        .ok_or_else(|| ApiError::not_found("meeting"))?;
    let changed = state.db.rename_speaker(&id, request.from.trim(), to)?;
    state.db.add_audit(
        &actor.0,
        "meeting.rename_speaker",
        &id,
        &format!("{} line(s)", changed),
    )?;
    Ok(Json(
        json!({ "renamed": changed, "from": request.from, "to": to }),
    ))
}
