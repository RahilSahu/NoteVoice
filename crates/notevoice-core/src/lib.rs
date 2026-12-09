//! NoteVoice.ai core: configuration, storage, engine transport, export.
//!
//! The core crate is transport-free business logic so the server, CLI and
//! tests all share one source of truth. Nothing here contacts the network
//! except [`engine::EngineClient`], which only ever talks to a configured
//! on-device inference service.

pub mod audio;
pub mod base64;
pub mod calendar;
pub mod config;
pub mod db;
pub mod docx;
pub mod engine;
pub mod events;
pub mod export;
pub mod models;
pub mod pdf;
pub mod presence;
pub mod queue;
pub mod redact;
pub mod security;
pub mod speakable;
pub mod stories;
pub mod subtitles;
pub mod transcode;
pub mod webhooks;

pub use config::Settings;
pub use db::Db;
pub use engine::EngineClient;
