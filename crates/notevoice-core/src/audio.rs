//! PCM utilities for multi-track composition (stories) and reference-sample
//! handling. Pure Rust, no codecs and no network: story clips are WAV files the
//! engine already produced, mixed at their timeline offsets.

/// A decoded 16-bit PCM WAV file.
pub struct PcmWav {
    pub samples: Vec<i16>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl PcmWav {
    pub fn duration_ms(&self) -> i64 {
        if self.sample_rate == 0 || self.channels == 0 {
            return 0;
        }
        let frames = self.samples.len() / self.channels as usize;
        (frames as i64 * 1000) / self.sample_rate as i64
    }

    /// Downmixes to mono float samples in -1.0..=1.0.
    pub fn mono_f32(&self) -> Vec<f32> {
        let channels = self.channels.max(1) as usize;
        self.samples
            .chunks(channels)
            .map(|frame| {
                let sum: f32 = frame.iter().map(|s| *s as f32 / 32768.0).sum();
                sum / channels as f32
            })
            .collect()
    }
}

/// Parses a canonical PCM WAV (8/16/24/32-bit integer). Float WAVs are rejected
/// with `None`; the engine always emits 16-bit PCM.
pub fn decode_pcm16(bytes: &[u8]) -> Option<PcmWav> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut channels = 1u16;
    let mut sample_rate = 16000u32;
    let mut bits = 16u16;
    let mut format = 1u16;
    let mut data: &[u8] = &[];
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
        if body > bytes.len() {
            break;
        }
        match id {
            b"fmt " if body + 16 <= bytes.len() => {
                format = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
                channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
                sample_rate = u32::from_le_bytes([
                    bytes[body + 4],
                    bytes[body + 5],
                    bytes[body + 6],
                    bytes[body + 7],
                ]);
                bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            }
            b"data" => {
                let end = (body + size).min(bytes.len());
                data = &bytes[body..end];
            }
            _ => {}
        }
        pos = body + size + (size % 2);
    }
    if data.is_empty() || channels == 0 || sample_rate == 0 {
        return None;
    }
    if format != 1 {
        return None;
    }
    let samples: Vec<i16> = match bits {
        8 => data
            .iter()
            .map(|b| ((*b as i32) - 128) as i16 * 256)
            .collect(),
        16 => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect(),
        24 => data
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| {
                let raw = (c[0] as i32) | ((c[1] as i32) << 8) | ((c[2] as i32) << 16);
                let signed = if raw & 0x0080_0000 != 0 {
                    raw - 0x0100_0000
                } else {
                    raw
                };
                (signed >> 8) as i16
            })
            .collect(),
        32 => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                let value = i32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                (value >> 16) as i16
            })
            .collect(),
        _ => return None,
    };
    Some(PcmWav {
        samples,
        sample_rate,
        channels,
    })
}

/// Linear resampling. The C++ core owns high-quality resampling; this is only
/// used to align short timeline clips that the engine emitted at another rate.
pub fn resample_linear(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == 0 || to == 0 || from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let out_len = ((samples.len() as f64) * ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for index in 0..out_len {
        let src = index as f64 / ratio;
        let base = src.floor() as usize;
        let frac = (src - base as f64) as f32;
        let a = *samples.get(base).unwrap_or(&0.0);
        let b = *samples.get(base + 1).unwrap_or(&a);
        out.push(a + (b - a) * frac);
    }
    out
}

/// Mixes mono tracks that start at `(offset_ms, samples)` into one buffer.
pub fn mix_tracks(tracks: &[(i64, Vec<f32>)], sample_rate: u32) -> Vec<f32> {
    if tracks.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let mut total = 0usize;
    for (offset_ms, samples) in tracks.iter() {
        let start = ((*offset_ms).max(0) as u64 * sample_rate as u64 / 1000) as usize;
        total = total.max(start + samples.len());
    }
    let mut buffer = vec![0f32; total];
    for (offset_ms, samples) in tracks.iter() {
        let start = ((*offset_ms).max(0) as u64 * sample_rate as u64 / 1000) as usize;
        for (index, sample) in samples.iter().enumerate() {
            if let Some(target) = buffer.get_mut(start + index) {
                *target += *sample;
            }
        }
    }
    buffer
}

/// Soft-limits and normalises a mix so overlapping clips never clip.
pub fn limit_mix(samples: &mut [f32], peak: f32) {
    let current = samples.iter().fold(0f32, |acc, s| acc.max(s.abs()));
    if current > peak && current > 0.0 {
        let gain = peak / current;
        for sample in samples.iter_mut() {
            *sample *= gain;
        }
    }
    for sample in samples.iter_mut() {
        *sample = sample.tanh();
    }
}

/// Encodes mono float samples as a canonical 16-bit PCM WAV.
pub fn encode_wav_pcm16(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let frames = samples.len();
    let data_len = frames * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for sample in samples {
        let scaled = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&scaled.to_le_bytes());
    }
    out
}

/// Decodes a WAV file to mono float samples at `target_rate`.
pub fn decode_to_mono(bytes: &[u8], target_rate: u32) -> Option<Vec<f32>> {
    let parsed = decode_pcm16(bytes)?;
    let mono = parsed.mono_f32();
    Some(resample_linear(&mono, parsed.sample_rate, target_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_roundtrip_preserves_shape() {
        let samples: Vec<f32> = (0..1000).map(|i| ((i as f32 / 50.0).sin()) * 0.5).collect();
        let bytes = encode_wav_pcm16(&samples, 24000);
        let parsed = decode_pcm16(&bytes).expect("decodes");
        assert_eq!(parsed.sample_rate, 24000);
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.samples.len(), samples.len());
        assert!(parsed.duration_ms() >= 40 && parsed.duration_ms() <= 42);
    }

    #[test]
    fn rejects_non_wav() {
        assert!(decode_pcm16(b"nope").is_none());
    }

    #[test]
    fn mix_places_tracks_at_offsets() {
        let a = vec![0.5f32; 100];
        let b = vec![0.25f32; 100];
        let mixed = mix_tracks(&[(0, a), (10, b)], 1000);
        // 10 ms at 1 kHz = 10 samples of offset.
        assert_eq!(mixed.len(), 110);
        assert!((mixed[0] - 0.5).abs() < 1e-6);
        assert!((mixed[10] - 0.75).abs() < 1e-6);
        assert!((mixed[105] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn limiter_never_exceeds_unity() {
        let mut mix = vec![2.5f32, -3.0, 0.1];
        limit_mix(&mut mix, 0.95);
        assert!(mix.iter().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn resampling_changes_length_proportionally() {
        let samples = vec![0.1f32; 4800];
        let out = resample_linear(&samples, 48000, 24000);
        assert!((out.len() as i64 - 2400).abs() <= 1);
    }
}
