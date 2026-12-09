//! Serial generation queue.
//!
//! TTS is queued, never blocking the HTTP layer, and executed one job at a
//! time so a single GPU is never contended. Jobs are persisted in SQLite, so a
//! crash leaves a recoverable trail instead of a lost generation.

use std::path::PathBuf;

use anyhow::{anyhow, Result};
use tokio::sync::mpsc;

use crate::db::Db;
use crate::engine::{wav_duration_ms, wav_sample_rate, EngineClient, TtsRequest};
use crate::events::{Event, EventBus};
use crate::models::Generation;
use crate::webhooks::Webhooks;

#[derive(Clone)]
pub struct GenerationQueue {
    tx: mpsc::Sender<String>,
    bus: EventBus,
}

impl GenerationQueue {
    pub fn start(
        db: Db,
        engine: EngineClient,
        audio_dir: PathBuf,
        default_engine: String,
        bus: EventBus,
    ) -> Self {
        Self::start_with_webhooks(
            db,
            engine,
            audio_dir,
            default_engine,
            bus,
            Webhooks::default(),
        )
    }

    /// Same worker as `start`, plus webhook fan-out on terminal states
    /// (`generation.completed` / `generation.failed`). Webhook delivery is
    /// best-effort and never changes the job outcome.
    pub fn start_with_webhooks(
        db: Db,
        engine: EngineClient,
        audio_dir: PathBuf,
        default_engine: String,
        bus: EventBus,
        webhooks: Webhooks,
    ) -> Self {
        let (tx, mut rx) = mpsc::channel::<String>(128);
        let worker_bus = bus.clone();
        tokio::spawn(async move {
            while let Some(id) = rx.recv().await {
                if let Err(error) = run_job(
                    &db,
                    &engine,
                    &audio_dir,
                    &default_engine,
                    &worker_bus,
                    &webhooks,
                    &id,
                )
                .await
                {
                    tracing::warn!(generation = %id, error = %error, "generation job errored");
                }
            }
        });
        Self { tx, bus }
    }

    pub async fn enqueue(&self, id: &str) -> Result<()> {
        self.bus.publish(Event::new(
            "generation",
            id,
            "queued",
            "waiting for the engine",
        ));
        self.tx
            .send(id.to_string())
            .await
            .map_err(|_| anyhow!("generation queue is closed"))
    }
}

async fn run_job(
    db: &Db,
    engine: &EngineClient,
    audio_dir: &std::path::Path,
    default_engine: &str,
    bus: &EventBus,
    webhooks: &Webhooks,
    id: &str,
) -> Result<()> {
    let Some(generation) = db.get_generation(id)? else {
        return Ok(());
    };
    if generation.status != "queued" && generation.status != "failed" {
        return Ok(());
    }

    db.set_generation_status(id, "running", None, None, 0, generation.sample_rate)?;
    bus.publish(Event::new(
        "generation",
        id,
        "running",
        "synthesising speech",
    ));

    match synthesize(db, engine, audio_dir, default_engine, &generation).await {
        Ok((path, duration_ms, sample_rate)) => {
            db.set_generation_status(
                id,
                "completed",
                None,
                Some(&path.to_string_lossy()),
                duration_ms,
                sample_rate,
            )?;
            bus.publish(Event::new(
                "generation",
                id,
                "completed",
                &format!("{:.1}s of audio ready", duration_ms as f64 / 1000.0),
            ));
            webhooks.fire(crate::webhooks::EVENT_GENERATION_COMPLETED, id);
            Ok(())
        }
        Err(error) => {
            let message = format!("{error:#}");
            db.set_generation_status(
                id,
                "failed",
                Some(&message),
                None,
                0,
                generation.sample_rate,
            )?;
            bus.publish(Event::new("generation", id, "failed", &message));
            webhooks.fire(crate::webhooks::EVENT_GENERATION_FAILED, id);
            Err(error)
        }
    }
}

async fn synthesize(
    db: &Db,
    engine: &EngineClient,
    audio_dir: &std::path::Path,
    _default_engine: &str,
    generation: &Generation,
) -> Result<(PathBuf, i64, i32)> {
    let voice = match &generation.voice_id {
        Some(voice_id) => db.get_voice(voice_id)?,
        None => None,
    };

    let effects = if generation.effects.is_empty() {
        voice
            .as_ref()
            .map(|v| v.default_effects.clone())
            .unwrap_or_default()
    } else {
        generation.effects.clone()
    };

    // Multi-sample profiles: condition the engine on every stored reference.
    let sample_paths = match &generation.voice_id {
        Some(voice_id) => db
            .list_voice_samples(voice_id)?
            .into_iter()
            .map(|sample| sample.path)
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };

    let request = TtsRequest {
        text: generation.text.clone(),
        engine: generation.engine.clone(),
        voice: voice
            .as_ref()
            .map(|v| voice_argument(v, &generation.engine)),
        sample_path: voice.as_ref().and_then(|v| v.sample_path.clone()),
        sample_paths,
        language: voice
            .as_ref()
            .map(|v| v.language.clone())
            .unwrap_or_else(|| "en".to_string()),
        effects,
        seed: generation.seed,
        // The persona rewrite happens once, when the take is requested with
        // `persona: true`; passing it here would rewrite every take implicitly.
        persona: String::new(),
        chunk_chars: 800,
        crossfade_ms: 45,
        speed: 1.0,
    };

    let bytes = engine.synthesize(&request).await?;
    if bytes.len() < 44 {
        return Err(anyhow!("engine returned an empty audio payload"));
    }

    std::fs::create_dir_all(audio_dir)?;
    let path = audio_dir.join(format!("{}.wav", generation.id));
    tokio::fs::write(&path, &bytes).await?;

    let duration_ms = wav_duration_ms(&bytes);
    let sample_rate = wav_sample_rate(&bytes).unwrap_or(generation.sample_rate);
    Ok((path, duration_ms, sample_rate))
}

/// What the engine receives as `voice`: a designed voice's description for
/// the VoiceDesign engine, otherwise the profile (or preset) name.
pub fn voice_argument(voice: &crate::models::Voice, engine: &str) -> String {
    let engine = if engine.is_empty() {
        voice.engine.as_str()
    } else {
        engine
    };
    if engine == "qwen-voicedesign" && !voice.description.trim().is_empty() {
        voice.description.trim().to_string()
    } else {
        voice.name.clone()
    }
}
