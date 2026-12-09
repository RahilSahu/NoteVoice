//! Client for the local Python inference service.
//!
//! The engine only listens on loopback (or an internal Docker network) and is
//! guarded by a shared token. No request ever leaves the deployment.

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

use crate::models::{ActionItem, Effect};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsRequest {
    pub text: String,
    pub engine: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub sample_path: Option<String>,
    /// Extra reference clips for multi-sample profiles.
    #[serde(default)]
    pub sample_paths: Vec<String>,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub seed: i64,
    #[serde(default)]
    pub persona: String,
    #[serde(default = "default_chunk")]
    pub chunk_chars: usize,
    #[serde(default = "default_crossfade")]
    pub crossfade_ms: u32,
    /// Speaking rate, 0.5–2.0 (engines that support it).
    #[serde(default = "default_speed")]
    pub speed: f32,
}

fn default_speed() -> f32 {
    1.0
}

fn default_chunk() -> usize {
    800
}

fn default_crossfade() -> u32 {
    45
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryRequest {
    pub transcript: String,
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub language: String,
    /// A user-defined summary template (Markdown section outline).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub custom_prompt: String,
    /// Opt-in cloud provider key, forwarded per request and never logged.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryResponse {
    pub content_md: String,
    #[serde(default)]
    pub actions: Vec<ActionItem>,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub warning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttResponse {
    pub text: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub segments: Vec<SttSegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttSegment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    #[serde(default)]
    pub speaker: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<SttWord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttWord {
    pub start_ms: i64,
    pub end_ms: i64,
    pub word: String,
}

/// Optional knobs for a transcription request.
#[derive(Debug, Clone, Default)]
pub struct SttOptions {
    /// Preferred engine (whisper-cpp, faster-whisper, parakeet).
    pub engine: String,
    /// none | segments | words
    pub timestamps: String,
    /// Known number of speakers for diarisation (0 = detect).
    pub speakers: u32,
}

/// Status and JSON body of an engine call, so the gateway can pass the
/// engine's own status (403 offline, 404 unknown model, 409 busy) through.
#[derive(Debug, Clone)]
pub struct EngineReply {
    pub status: u16,
    pub body: serde_json::Value,
}

#[derive(Clone)]
pub struct EngineClient {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl EngineClient {
    pub fn new(base: impl Into<String>, token: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(900))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
            token: token.into(),
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let builder = self.http.request(method, format!("{}{}", self.base, path));
        if self.token.is_empty() {
            builder
        } else {
            builder.header("x-notevoice-token", &self.token)
        }
    }

    /// Generic JSON call used by the proxy routes (model hub, readiness, dubbing).
    pub async fn call_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<EngineReply> {
        let mut builder = self.request(method, path);
        if let Some(body) = body {
            builder = builder.json(body);
        }
        let response = builder.send().await.context("engine unreachable")?;
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        let body = serde_json::from_str(&text).unwrap_or_else(
            |_| serde_json::json!({ "detail": text.chars().take(400).collect::<String>() }),
        );
        Ok(EngineReply { status, body })
    }

    pub async fn health(&self) -> Result<serde_json::Value> {
        let response = self
            .request(reqwest::Method::GET, "/health")
            .send()
            .await
            .context("engine unreachable")?;
        let response = response.error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn engines(&self) -> Result<serde_json::Value> {
        let response = self
            .request(reqwest::Method::GET, "/engines")
            .send()
            .await?;
        let response = response.error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn synthesize(&self, request: &TtsRequest) -> Result<Vec<u8>> {
        let response = self
            .request(reqwest::Method::POST, "/tts")
            .json(request)
            .send()
            .await
            .context("tts request failed")?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("engine returned {status}: {body}"));
        }
        Ok(response.bytes().await?.to_vec())
    }

    pub async fn transcribe(
        &self,
        audio: Vec<u8>,
        filename: &str,
        model: &str,
        language: &str,
        diarize: bool,
    ) -> Result<SttResponse> {
        self.transcribe_with(
            audio,
            filename,
            model,
            language,
            diarize,
            &SttOptions::default(),
        )
        .await
    }

    pub async fn transcribe_with(
        &self,
        audio: Vec<u8>,
        filename: &str,
        model: &str,
        language: &str,
        diarize: bool,
        options: &SttOptions,
    ) -> Result<SttResponse> {
        let part = reqwest::multipart::Part::bytes(audio)
            .file_name(filename.to_string())
            .mime_str("audio/wav")?;
        let timestamps = if options.timestamps.is_empty() {
            "segments"
        } else {
            options.timestamps.as_str()
        };
        let form = reqwest::multipart::Form::new()
            .part("audio", part)
            .text("model", model.to_string())
            .text("language", language.to_string())
            .text("diarize", if diarize { "true" } else { "false" })
            .text("engine", options.engine.clone())
            .text("timestamps", timestamps.to_string())
            .text("speakers", options.speakers.to_string());
        let response = self
            .request(reqwest::Method::POST, "/stt")
            .multipart(form)
            .send()
            .await
            .context("stt request failed")?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("engine returned {status}: {body}"));
        }
        Ok(response.json().await?)
    }

    pub async fn summarize(&self, request: &SummaryRequest) -> Result<SummaryResponse> {
        let response = self
            .request(reqwest::Method::POST, "/llm/summarize")
            .json(request)
            .send()
            .await
            .context("summarize request failed")?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("engine returned {status}: {body}"));
        }
        Ok(response.json().await?)
    }

    pub async fn refine(&self, text: &str, level: &str, persona: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct RefineResponse {
            text: String,
        }
        let response = self
            .request(reqwest::Method::POST, "/llm/refine")
            .json(&serde_json::json!({ "text": text, "level": level, "persona": persona }))
            .send()
            .await?;
        let response = response.error_for_status()?;
        let parsed: RefineResponse = response.json().await?;
        Ok(parsed.text)
    }

    pub async fn transcribe_chunk(
        &self,
        audio: Vec<u8>,
        session_id: &str,
        model: &str,
        language: &str,
        final_chunk: bool,
    ) -> Result<serde_json::Value> {
        let part = reqwest::multipart::Part::bytes(audio)
            .file_name(format!("{session_id}.wav"))
            .mime_str("audio/wav")?;
        let form = reqwest::multipart::Form::new()
            .part("audio", part)
            .text("session_id", session_id.to_string())
            .text("model", model.to_string())
            .text("language", language.to_string())
            .text("final", if final_chunk { "true" } else { "false" });
        let response = self
            .request(reqwest::Method::POST, "/stt/chunk")
            .multipart(form)
            .send()
            .await
            .context("streaming stt request failed")?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("engine returned {status}: {body}"));
        }
        Ok(response.json().await?)
    }

    pub async fn chat(
        &self,
        question: &str,
        transcript: &str,
        provider: &str,
        model: &str,
    ) -> Result<serde_json::Value> {
        self.chat_with(question, transcript, provider, model, "", "")
            .await
    }

    /// Meeting chat with optional per-request provider credentials.
    pub async fn chat_with(
        &self,
        question: &str,
        transcript: &str,
        provider: &str,
        model: &str,
        api_key: &str,
        base_url: &str,
    ) -> Result<serde_json::Value> {
        let response = self
            .request(reqwest::Method::POST, "/chat")
            .json(&serde_json::json!({
                "question": question,
                "transcript": transcript,
                "provider": provider,
                "model": model,
                "api_key": api_key,
                "base_url": base_url,
            }))
            .send()
            .await
            .context("chat request failed")?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("engine returned {status}: {body}"));
        }
        Ok(response.json().await?)
    }

    pub async fn models(&self) -> Result<serde_json::Value> {
        let response = self.request(reqwest::Method::GET, "/models").send().await?;
        let response = response.error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn download_model(&self, name: &str, url: &str) -> Result<serde_json::Value> {
        let response = self
            .request(reqwest::Method::POST, &format!("/models/{name}/download"))
            .json(&serde_json::json!({ "url": url }))
            .send()
            .await
            .context("model download failed")?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!("engine returned {status}: {body}"));
        }
        Ok(response.json().await?)
    }

    pub async fn unload_model(&self, name: &str) -> Result<serde_json::Value> {
        let response = self
            .request(reqwest::Method::POST, &format!("/models/{name}/unload"))
            .send()
            .await
            .context("model unload failed")?;
        let response = response.error_for_status()?;
        Ok(response.json().await?)
    }

    pub async fn diarize(&self, audio: Vec<u8>, filename: &str) -> Result<serde_json::Value> {
        let part = reqwest::multipart::Part::bytes(audio)
            .file_name(filename.to_string())
            .mime_str("audio/wav")?;
        let form = reqwest::multipart::Form::new().part("audio", part);
        let response = self
            .request(reqwest::Method::POST, "/diarize")
            .multipart(form)
            .send()
            .await?;
        let response = response.error_for_status()?;
        Ok(response.json().await?)
    }
}

/// Sample rate of a canonical WAV file, if the header can be parsed.
pub fn wav_sample_rate(bytes: &[u8]) -> Option<i32> {
    if bytes.len() < 28 {
        return None;
    }
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if id == b"fmt " && pos + 12 < bytes.len() {
            let body = pos + 8;
            let rate = u32::from_le_bytes([
                bytes[body + 4],
                bytes[body + 5],
                bytes[body + 6],
                bytes[body + 7],
            ]);
            return Some(rate as i32);
        }
        pos = pos + 8 + size + (size % 2);
    }
    None
}

/// Duration of a canonical 16-bit PCM WAV, in milliseconds.
pub fn wav_duration_ms(bytes: &[u8]) -> i64 {
    if bytes.len() < 44 {
        return 0;
    }
    let mut channels = 1u32;
    let mut rate = 16000u32;
    let mut bits = 16u32;
    let mut data_len = 0usize;
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body = pos + 8;
        if id == b"fmt " && body + 16 <= bytes.len() {
            channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]) as u32;
            rate = u32::from_le_bytes([
                bytes[body + 4],
                bytes[body + 5],
                bytes[body + 6],
                bytes[body + 7],
            ]);
            bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]) as u32;
        } else if id == b"data" {
            data_len = size.min(bytes.len() - body);
        }
        pos = body + size + (size % 2);
    }
    let bytes_per_frame = (channels.max(1) * bits.max(8) / 8) as usize;
    if bytes_per_frame == 0 || rate == 0 {
        return 0;
    }
    let frames = data_len / bytes_per_frame;
    (frames as i64 * 1000) / rate as i64
}
