//! Global push-to-talk dictation: native microphone capture (cpal), local
//! transcription and cleanup through the embedded gateway, then the text is
//! placed on the clipboard and pasted into whatever app has focus.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

#[derive(Default)]
pub struct Dictation {
    recording: Arc<AtomicBool>,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: Arc<Mutex<u32>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Dictation {
    pub fn is_recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }

    /// Starts capturing from the default input device on a dedicated thread
    /// (audio streams are not `Send` on every platform).
    pub fn start(&self) -> anyhow::Result<()> {
        if self.is_recording() {
            return Ok(());
        }
        self.samples.lock().map(|mut s| s.clear()).ok();
        self.recording.store(true, Ordering::SeqCst);
        let recording = self.recording.clone();
        let samples = self.samples.clone();
        let rate = self.rate.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let handle = std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<cpal::Stream> {
                let host = cpal::default_host();
                let device = host
                    .default_input_device()
                    .ok_or_else(|| anyhow::anyhow!("no microphone found"))?;
                let config = device.default_input_config()?;
                let channels = config.channels() as usize;
                *rate.lock().unwrap() = config.sample_rate().0;
                let sink = samples.clone();
                let on_error = |error| tracing::warn!("microphone stream error: {error}");
                let stream = match config.sample_format() {
                    cpal::SampleFormat::F32 => device.build_input_stream(
                        &config.into(),
                        move |data: &[f32], _| push(&sink, data.iter().copied(), channels),
                        on_error,
                        None,
                    )?,
                    cpal::SampleFormat::I16 => device.build_input_stream(
                        &config.into(),
                        move |data: &[i16], _| {
                            push(&sink, data.iter().map(|s| *s as f32 / 32768.0), channels)
                        },
                        on_error,
                        None,
                    )?,
                    cpal::SampleFormat::U16 => device.build_input_stream(
                        &config.into(),
                        move |data: &[u16], _| {
                            push(
                                &sink,
                                data.iter().map(|s| (*s as f32 - 32768.0) / 32768.0),
                                channels,
                            )
                        },
                        on_error,
                        None,
                    )?,
                    other => anyhow::bail!("unsupported microphone sample format {other:?}"),
                };
                stream.play()?;
                Ok(stream)
            })();
            match result {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    while recording.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                    }
                    drop(stream);
                }
                Err(error) => {
                    recording.store(false, Ordering::SeqCst);
                    let _ = ready_tx.send(Err(error.to_string()));
                }
            }
        });
        *self.worker.lock().unwrap() = Some(handle);
        match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => anyhow::bail!(message),
            Err(_) => anyhow::bail!("the microphone did not start"),
        }
    }

    /// Stops capture and returns 16 kHz mono WAV bytes.
    pub fn stop(&self) -> Vec<u8> {
        self.recording.store(false, Ordering::SeqCst);
        if let Some(handle) = self.worker.lock().unwrap().take() {
            let _ = handle.join();
        }
        let samples = std::mem::take(&mut *self.samples.lock().unwrap());
        let rate = *self.rate.lock().unwrap();
        encode_wav(&resample(&samples, rate.max(1), 16_000), 16_000)
    }
}

fn push(sink: &Arc<Mutex<Vec<f32>>>, data: impl Iterator<Item = f32>, channels: usize) {
    if let Ok(mut buffer) = sink.lock() {
        let frame: Vec<f32> = data.collect();
        for chunk in frame.chunks(channels.max(1)) {
            buffer.push(chunk.iter().sum::<f32>() / chunk.len() as f32);
        }
    }
}

pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = (input.len() as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            let position = i as f64 * ratio;
            let index = position as usize;
            let frac = (position - index as f64) as f32;
            let a = input[index.min(input.len() - 1)];
            let b = input[(index + 1).min(input.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

pub fn encode_wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// Transcribes (with dictation cleanup) through the embedded gateway.
pub async fn transcribe(
    gateway: &str,
    api_key: Option<&str>,
    wav: Vec<u8>,
) -> anyhow::Result<String> {
    let part = reqwest::multipart::Part::bytes(wav)
        .file_name("dictation.wav")
        .mime_str("audio/wav")?;
    let form = reqwest::multipart::Form::new()
        .part("audio", part)
        .text("refine", "true")
        .text("language", "auto");
    let mut request = reqwest::Client::new()
        .post(format!("{gateway}/api/v1/transcribe"))
        .timeout(std::time::Duration::from_secs(300))
        .multipart(form);
    if let Some(key) = api_key {
        request = request.bearer_auth(key);
    }
    let response = request.send().await?;
    if !response.status().is_success() {
        anyhow::bail!(
            "transcription failed: {}",
            response.text().await.unwrap_or_default()
        );
    }
    let capture: serde_json::Value = response.json().await?;
    let refined = capture
        .get("refined")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let text = if refined.is_empty() {
        capture
            .get("transcript")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
    } else {
        refined
    };
    Ok(text.to_string())
}

/// Puts `text` on the clipboard, sends the platform paste shortcut, then
/// puts back whatever text the user had copied before dictating.
pub fn paste(text: &str) -> anyhow::Result<()> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    let mut clipboard = arboard::Clipboard::new()?;
    let previous = clipboard.get_text().ok();
    clipboard.set_text(text.to_string())?;
    std::thread::sleep(std::time::Duration::from_millis(80));
    let typed = (|| -> anyhow::Result<()> {
        let mut enigo = Enigo::new(&Settings::default())?;
        let modifier = if cfg!(target_os = "macos") {
            Key::Meta
        } else {
            Key::Control
        };
        enigo.key(modifier, Direction::Press)?;
        enigo.key(Key::Unicode('v'), Direction::Click)?;
        enigo.key(modifier, Direction::Release)?;
        Ok(())
    })();
    if typed.is_ok() {
        // Give the target app time to read the clipboard before restoring it.
        std::thread::sleep(std::time::Duration::from_millis(400));
        if let Some(previous) = previous {
            let _ = clipboard.set_text(previous);
        }
    }
    // If the key press failed the transcript stays on the clipboard, so the
    // user can still paste it by hand.
    typed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_and_resampling() {
        let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
        let down = resample(&tone, 48_000, 16_000);
        assert_eq!(down.len(), 16_000);
        let wav = encode_wav(&down, 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 32_000);
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            16_000
        );
    }
}
