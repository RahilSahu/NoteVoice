//! Stories: multi-track timeline composition (Voicebox's stories editor).
//!
//! Each clip is synthesised on-device, then every clip is mixed into one WAV at
//! its timeline offset. Rendering is synchronous because stories are short and
//! the engine queue already serialises GPU work; the status field makes the
//! progress visible to the console.

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use serde_json::{json, Value};

use notevoice_core::audio;
use notevoice_core::engine::{wav_duration_ms, TtsRequest};
use notevoice_core::stories::*;

use crate::auth::{Actor, Caller};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use notevoice_core::db::Owned;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/stories", get(list_stories).post(create_story))
        .route(
            "/stories/:id",
            get(get_story).patch(update_story).delete(delete_story),
        )
        .route("/stories/:id/clips", get(list_clips).post(add_clip))
        .route(
            "/stories/:id/clips/:clip_id",
            patch(update_clip).delete(delete_clip),
        )
        .route("/stories/:id/render", post(render_story))
        .route("/stories/:id/audio", get(story_audio))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
}

async fn list_stories(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Json<Value>> {
    let stories = state.db.list_stories(caller.filter(&state))?;
    Ok(Json(json!({ "stories": stories, "count": stories.len() })))
}

async fn create_story(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Extension(caller): Extension<Caller>,
    Json(payload): Json<NewStory>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let story = state.db.create_story(&payload)?;
    state.db.set_owner(Owned::Story, &story.id, &caller.owner)?;
    state
        .db
        .add_audit(&actor.0, "story.create", &story.id, &story.title)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "story": story, "clips": [] })),
    ))
}

async fn get_story(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let story = state
        .db
        .get_story(&id)?
        .ok_or_else(|| ApiError::not_found("story"))?;
    let clips = state.db.list_clips(&id)?;
    let tracks = clips
        .iter()
        .map(|clip| clip.track)
        .max()
        .map(|max| max + 1)
        .unwrap_or(1);
    Ok(Json(
        json!({ "story": story, "clips": clips, "tracks": tracks }),
    ))
}

async fn update_story(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<StoryUpdate>,
) -> ApiResult<Json<Story>> {
    state
        .db
        .update_story(&id, &patch)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("story"))
}

async fn delete_story(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let story = state
        .db
        .get_story(&id)?
        .ok_or_else(|| ApiError::not_found("story"))?;
    if let Some(path) = &story.audio_path {
        std::fs::remove_file(path).ok();
    }
    state.db.delete_story(&id)?;
    state
        .db
        .add_audit(&actor.0, "story.delete", &id, &story.title)?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

async fn list_clips(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "clips": state.db.list_clips(&id)? })))
}

async fn add_clip(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    Json(payload): Json<NewClip>,
) -> ApiResult<(StatusCode, Json<StoryClip>)> {
    crate::auth::ensure_voice_visible(&state, &caller, payload.voice_id.as_deref())?;
    state
        .db
        .get_story(&id)?
        .ok_or_else(|| ApiError::not_found("story"))?;
    if payload.text.trim().is_empty() {
        return Err(ApiError::bad_request("clip text is required"));
    }
    let clip = state.db.add_clip(&id, &payload)?;
    Ok((StatusCode::CREATED, Json(clip)))
}

async fn update_clip(
    State(state): State<AppState>,
    Extension(caller): Extension<Caller>,
    Path((story, clip_id)): Path<(String, String)>,
    Json(patch): Json<ClipUpdate>,
) -> ApiResult<Json<StoryClip>> {
    clip_in_story(&state, &story, &clip_id)?;
    crate::auth::ensure_voice_visible(&state, &caller, patch.voice_id.as_deref())?;
    state
        .db
        .update_clip(&clip_id, &patch)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("clip"))
}

/// The clip must belong to the story in the path: the story is what the
/// ownership guard checked, so a clip id from another story is refused.
fn clip_in_story(state: &AppState, story: &str, clip_id: &str) -> ApiResult<()> {
    match state.db.get_clip(clip_id)? {
        Some(clip) if clip.story_id == story => Ok(()),
        _ => Err(ApiError::not_found("clip")),
    }
}

async fn delete_clip(
    State(state): State<AppState>,
    Path((story, clip_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    clip_in_story(&state, &story, &clip_id)?;
    if !state.db.delete_clip(&clip_id)? {
        return Err(ApiError::not_found("clip"));
    }
    Ok(Json(json!({ "deleted": true, "id": clip_id })))
}

async fn render_story(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<String>,
) -> ApiResult<Json<Story>> {
    let story = state
        .db
        .get_story(&id)?
        .ok_or_else(|| ApiError::not_found("story"))?;
    let clips = state.db.list_clips(&id)?;
    if clips.is_empty() {
        return Err(ApiError::bad_request(
            "add at least one clip before rendering",
        ));
    }

    state
        .db
        .set_story_status(&id, "rendering", None, story.duration_ms, None)?;

    match render_inner(&state, &story, &clips).await {
        Ok((path, duration_ms)) => {
            state.db.set_story_status(
                &id,
                "completed",
                Some(&path.to_string_lossy()),
                duration_ms,
                None,
            )?;
            state.db.add_audit(
                &actor.0,
                "story.render",
                &id,
                &format!(
                    "{} clip(s), {:.1}s",
                    clips.len(),
                    duration_ms as f64 / 1000.0
                ),
            )?;
            state
                .db
                .get_story(&id)?
                .map(Json)
                .ok_or_else(|| ApiError::not_found("story"))
        }
        Err(error) => {
            let message = format!("{error:#}");
            state
                .db
                .set_story_status(&id, "failed", None, 0, Some(&message))?;
            Err(ApiError::from(error))
        }
    }
}

async fn render_inner(
    state: &AppState,
    story: &Story,
    clips: &[StoryClip],
) -> anyhow::Result<(std::path::PathBuf, i64)> {
    let directory = state.settings.data_dir.join("stories").join(&story.id);
    std::fs::create_dir_all(&directory)?;

    let mut rendered: Vec<(i64, Vec<u8>)> = Vec::new();
    for clip in clips {
        let voice = match &clip.voice_id {
            Some(voice_id) => state.db.get_voice(voice_id)?,
            None => None,
        };
        let sample_paths = match &clip.voice_id {
            Some(voice_id) => state
                .db
                .list_voice_samples(voice_id)?
                .into_iter()
                .map(|sample| sample.path)
                .collect(),
            None => Vec::new(),
        };
        let request = TtsRequest {
            text: clip.text.clone(),
            engine: clip
                .engine
                .clone()
                .or_else(|| voice.as_ref().map(|v| v.engine.clone()))
                .unwrap_or_else(|| state.settings.default_tts_engine.clone()),
            voice: voice.as_ref().map(|v| {
                notevoice_core::queue::voice_argument(v, clip.engine.as_deref().unwrap_or(""))
            }),
            sample_path: voice.as_ref().and_then(|v| v.sample_path.clone()),
            sample_paths,
            language: voice
                .as_ref()
                .map(|v| v.language.clone())
                .unwrap_or_else(|| story.language.clone()),
            effects: if clip.effects.is_empty() {
                voice
                    .as_ref()
                    .map(|v| v.default_effects.clone())
                    .unwrap_or_default()
            } else {
                clip.effects.clone()
            },
            seed: 0,
            persona: String::new(),
            chunk_chars: 800,
            crossfade_ms: 45,
            speed: 1.0,
        };
        let bytes = state.engine.synthesize(&request).await?;
        let duration_ms = wav_duration_ms(&bytes);
        let path = directory.join(format!("{}.wav", clip.id));
        tokio::fs::write(&path, &bytes).await?;
        state
            .db
            .set_clip_audio(&clip.id, &path.to_string_lossy(), duration_ms)?;
        rendered.push((clip.position_ms, bytes));
    }

    let sample_rate = 24_000u32;
    let tracks: Vec<(i64, Vec<f32>)> = rendered
        .iter()
        .filter_map(|(offset, bytes)| {
            audio::decode_to_mono(bytes, sample_rate).map(|samples| (*offset, samples))
        })
        .collect();
    if tracks.is_empty() {
        anyhow::bail!("no clip audio could be decoded (expected 16-bit PCM WAV)");
    }
    let mut mixed = audio::mix_tracks(&tracks, sample_rate);
    audio::limit_mix(&mut mixed, 0.95);
    let wav = audio::encode_wav_pcm16(&mixed, sample_rate);

    let path = directory.join("story.wav");
    tokio::fs::write(&path, &wav).await?;
    let duration_ms = (mixed.len() as i64 * 1000) / sample_rate as i64;
    Ok((path, duration_ms))
}

async fn story_audio(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<super::audio::FormatQuery>,
) -> ApiResult<axum::response::Response> {
    let story = state
        .db
        .get_story(&id)?
        .ok_or_else(|| ApiError::not_found("story"))?;
    let path = story
        .audio_path
        .ok_or_else(|| ApiError::conflict("story has not been rendered yet"))?;
    let bytes = std::fs::read(&path).map_err(|_| ApiError::not_found("story audio"))?;
    // Audiobook chapters: one per clip start on the timeline (merged when clips overlap).
    let clips = state.db.list_clips(&id)?;
    let total = story.duration_ms.max(1);
    let mut chapters: Vec<notevoice_core::transcode::Chapter> = Vec::new();
    for clip in &clips {
        let start = clip.position_ms.clamp(0, total - 1);
        if let Some(last) = chapters.last() {
            if start <= last.start_ms {
                continue;
            }
        }
        if let Some(last) = chapters.last_mut() {
            last.end_ms = start;
        }
        let title: String = clip
            .text
            .split_whitespace()
            .take(8)
            .collect::<Vec<_>>()
            .join(" ");
        chapters.push(notevoice_core::transcode::Chapter {
            start_ms: start,
            end_ms: total,
            title,
        });
    }
    let meta = notevoice_core::transcode::Metadata {
        title: story.title.clone(),
        artist: "NoteVoice".into(),
        album: story.title.clone(),
        chapters,
    };
    let name = super::safe_filename(&story.title);
    super::audio::encode_for_download(bytes, query.format.as_deref(), &name, meta).await
}
