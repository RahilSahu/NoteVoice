//! Domain model. Everything is serialised as JSON over the local API and
//! stored in the on-device SQLite database.

use serde::{Deserialize, Serialize};

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    pub platform: String,
    pub status: String,
    pub language: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub participants: Vec<String>,
    pub notes: String,
    pub duration_ms: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewMeeting {
    pub title: String,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub participants: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingUpdate {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub language: Option<String>,
    pub status: Option<String>,
    pub ended_at: Option<String>,
    pub participants: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Segment {
    pub id: String,
    pub meeting_id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub speaker: String,
    pub text: String,
    pub confidence: f64,
    pub source: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewSegment {
    pub start_ms: i64,
    pub end_ms: i64,
    #[serde(default)]
    pub speaker: Option<String>,
    pub text: String,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_confidence() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActionItem {
    pub owner: String,
    pub task: String,
    #[serde(default)]
    pub due: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub meeting_id: String,
    pub template: String,
    pub provider: String,
    pub model: String,
    pub content_md: String,
    pub actions: Vec<ActionItem>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Effect {
    pub kind: String,
    #[serde(default = "unity")]
    pub amount: f64,
}

fn unity() -> f64 {
    0.5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub description: String,
    pub language: String,
    pub engine: String,
    pub sample_path: Option<String>,
    pub sample_seconds: f64,
    pub persona: String,
    pub default_effects: Vec<Effect>,
    pub is_preset: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewVoice {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_engine")]
    pub engine: String,
    #[serde(default)]
    pub persona: String,
    #[serde(default)]
    pub default_effects: Vec<Effect>,
    /// Base64 encoded WAV/MP3 reference sample for zero-shot cloning.
    #[serde(default)]
    pub sample_base64: Option<String>,
    #[serde(default)]
    pub sample_seconds: f64,
}

fn default_language() -> String {
    "en".to_string()
}

fn default_engine() -> String {
    "kokoro".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Generation {
    pub id: String,
    pub voice_id: Option<String>,
    pub text: String,
    pub engine: String,
    pub status: String,
    pub error: Option<String>,
    pub audio_path: Option<String>,
    pub duration_ms: i64,
    pub sample_rate: i32,
    pub effects: Vec<Effect>,
    pub version_of: Option<String>,
    pub take: i32,
    pub seed: i64,
    pub favorite: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewGeneration {
    pub text: String,
    #[serde(default)]
    pub voice_id: Option<String>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub version_of: Option<String>,
    #[serde(default)]
    pub take: Option<i32>,
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub persona: bool,
}

/// One timed piece of a transcript (capture segments, subtitle cues).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TimedText {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capture {
    pub id: String,
    pub transcript: String,
    pub refined: String,
    pub audio_path: Option<String>,
    pub duration_ms: i64,
    pub stt_model: String,
    pub language: String,
    pub created_at: String,
    /// Segment timings from the recogniser (empty for captures made before 0.3).
    #[serde(default)]
    pub segments: Vec<TimedText>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Speaker {
    pub id: String,
    pub meeting_id: String,
    pub label: String,
    pub display_name: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub at: String,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyRecord {
    pub id: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub kind: String,
    pub id: String,
    pub meeting_id: Option<String>,
    pub title: String,
    pub snippet: String,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StorageStats {
    pub meetings: i64,
    pub segments: i64,
    pub voices: i64,
    pub generations: i64,
    pub captures: i64,
    pub audio_bytes: u64,
}
