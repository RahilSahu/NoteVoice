//! Audio export formats beyond WAV: MP3, M4A/M4B audiobooks with chapters,
//! FLAC, Ogg Opus, AAC and raw PCM.
//!
//! Everything is rendered as WAV internally; this module converts at the edge
//! with a local `ffmpeg` (found via `NOTEVOICE_FFMPEG`, `NOTEVOICE_FFMPEG_DIR`
//! or `PATH`). Raw PCM needs no ffmpeg at all. Nothing is fetched from the
//! network, and ffmpeg runs with a fixed argument list on temp files.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Wav,
    Mp3,
    M4a,
    M4b,
    Flac,
    Opus,
    Aac,
    Pcm,
}

pub const ALL: [&str; 8] = ["wav", "mp3", "m4a", "m4b", "flac", "opus", "aac", "pcm"];

impl Format {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "wav" | "wave" => Self::Wav,
            "mp3" => Self::Mp3,
            "m4a" | "mp4" => Self::M4a,
            "m4b" | "audiobook" => Self::M4b,
            "flac" => Self::Flac,
            "opus" | "ogg" => Self::Opus,
            "aac" => Self::Aac,
            "pcm" | "raw" => Self::Pcm,
            _ => return None,
        })
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::M4b => "m4b",
            Self::Flac => "flac",
            Self::Opus => "opus",
            Self::Aac => "aac",
            Self::Pcm => "pcm",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Wav => "audio/wav",
            Self::Mp3 => "audio/mpeg",
            Self::M4a | Self::M4b => "audio/mp4",
            Self::Flac => "audio/flac",
            Self::Opus => "audio/ogg",
            Self::Aac => "audio/aac",
            Self::Pcm => "audio/L16",
        }
    }

    pub fn needs_ffmpeg(self) -> bool {
        !matches!(self, Self::Wav | Self::Pcm)
    }

    fn codec_args(self) -> &'static [&'static str] {
        match self {
            Self::Mp3 => &["-c:a", "libmp3lame", "-q:a", "2"],
            Self::M4a | Self::M4b => &["-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart"],
            Self::Flac => &["-c:a", "flac"],
            Self::Opus => &["-c:a", "libopus", "-b:a", "64k"],
            Self::Aac => &["-c:a", "aac", "-b:a", "128k", "-f", "adts"],
            Self::Wav | Self::Pcm => &[],
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Chapter {
    pub start_ms: i64,
    pub end_ms: i64,
    pub title: String,
}

#[derive(Debug, Clone, Default)]
pub struct Metadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub chapters: Vec<Chapter>,
}

/// The ffmpeg binary to use, if any.
pub fn ffmpeg_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("NOTEVOICE_FFMPEG") {
        let path = PathBuf::from(explicit.trim());
        if path.is_file() {
            return Some(path);
        }
        if let Some(found) = which(explicit.trim()) {
            return Some(found);
        }
    }
    let exe = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Ok(dir) = std::env::var("NOTEVOICE_FFMPEG_DIR") {
        let path = PathBuf::from(dir.trim()).join(exe);
        if path.is_file() {
            return Some(path);
        }
    }
    which(exe)
}

fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

pub fn available() -> bool {
    ffmpeg_path().is_some()
}

/// Raw little-endian PCM samples from a WAV file (the `data` chunk).
pub fn wav_to_pcm(wav: &[u8]) -> Result<Vec<u8>> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        bail!("not a WAV file");
    }
    let mut offset = 12;
    while offset + 8 <= wav.len() {
        let id = &wav[offset..offset + 4];
        let size = u32::from_le_bytes([
            wav[offset + 4],
            wav[offset + 5],
            wav[offset + 6],
            wav[offset + 7],
        ]) as usize;
        let body = offset + 8;
        if id == b"data" {
            let end = (body + size).min(wav.len());
            return Ok(wav[body..end].to_vec());
        }
        offset = body + size + (size & 1);
    }
    bail!("WAV has no data chunk")
}

fn escape_meta(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '\n' | '\r') {
            out.push(' ');
            continue;
        }
        if matches!(c, '=' | ';' | '#' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// FFMETADATA1 document with global tags and chapters.
pub fn ffmetadata(meta: &Metadata) -> String {
    let mut doc = String::from(";FFMETADATA1\n");
    if !meta.title.is_empty() {
        doc.push_str(&format!("title={}\n", escape_meta(&meta.title)));
    }
    if !meta.artist.is_empty() {
        doc.push_str(&format!("artist={}\n", escape_meta(&meta.artist)));
    }
    if !meta.album.is_empty() {
        doc.push_str(&format!("album={}\n", escape_meta(&meta.album)));
    }
    doc.push_str("encoder=NoteVoice\n");
    for chapter in &meta.chapters {
        doc.push_str("\n[CHAPTER]\nTIMEBASE=1/1000\n");
        doc.push_str(&format!(
            "START={}\nEND={}\n",
            chapter.start_ms.max(0),
            chapter.end_ms.max(chapter.start_ms + 1)
        ));
        doc.push_str(&format!("title={}\n", escape_meta(&chapter.title)));
    }
    doc
}

pub fn is_wav(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

/// Decodes any audio or video container (mp3, m4a, webm, ogg, mp4, …) to
/// 16 kHz mono 16-bit WAV for transcription. WAV input passes through.
pub async fn decode_to_wav(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if is_wav(&bytes) {
        return Ok(bytes);
    }
    let ffmpeg = ffmpeg_path().ok_or_else(|| {
        anyhow!("this file is not WAV; decoding it needs ffmpeg on this host (or upload a .wav)")
    })?;
    let dir = std::env::temp_dir().join(format!(
        "notevoice-decode-{}",
        uuid::Uuid::new_v4().simple()
    ));
    tokio::fs::create_dir_all(&dir).await?;
    let input = dir.join("input.bin");
    let output = dir.join("out.wav");
    tokio::fs::write(&input, &bytes).await?;
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(&input)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(&output)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let result = async {
        let child = command.spawn().context("could not start ffmpeg")?;
        let finished = tokio::time::timeout(Duration::from_secs(1800), child.wait_with_output())
            .await
            .map_err(|_| anyhow!("ffmpeg timed out"))??;
        if !finished.status.success() {
            let stderr = String::from_utf8_lossy(&finished.stderr);
            bail!(
                "could not decode the audio: {}",
                stderr.lines().last().unwrap_or("unknown format")
            );
        }
        Ok(tokio::fs::read(&output).await?)
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    result
}

/// Converts WAV bytes to `format`. WAV passes through untouched.
pub async fn transcode(wav: Vec<u8>, format: Format, meta: &Metadata) -> Result<Vec<u8>> {
    match format {
        Format::Wav => return Ok(wav),
        Format::Pcm => return wav_to_pcm(&wav),
        _ => {}
    }
    let ffmpeg = ffmpeg_path().ok_or_else(|| {
        anyhow!(
            "{} export needs ffmpeg on this host (install it, or set NOTEVOICE_FFMPEG)",
            format.extension()
        )
    })?;
    let dir = std::env::temp_dir().join(format!(
        "notevoice-transcode-{}",
        uuid::Uuid::new_v4().simple()
    ));
    tokio::fs::create_dir_all(&dir).await?;
    let result = run(&ffmpeg, &dir, wav, format, meta).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    result
}

async fn run(
    ffmpeg: &PathBuf,
    dir: &std::path::Path,
    wav: Vec<u8>,
    format: Format,
    meta: &Metadata,
) -> Result<Vec<u8>> {
    let input = dir.join("in.wav");
    let output = dir.join(format!("out.{}", format.extension()));
    tokio::fs::write(&input, &wav).await?;
    let metadata_file = dir.join("meta.txt");
    tokio::fs::write(&metadata_file, ffmetadata(meta)).await?;

    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(&input)
        .arg("-f")
        .arg("ffmetadata")
        .arg("-i")
        .arg(&metadata_file)
        .args(["-map", "0:a", "-map_metadata", "1"]);
    if !meta.chapters.is_empty() {
        command.args(["-map_chapters", "1"]);
    }
    command.args(format.codec_args());
    if format == Format::M4b {
        command.args(["-f", "ipod"]);
    }
    command.arg(&output);
    command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    command.kill_on_drop(true);

    let child = command.spawn().context("could not start ffmpeg")?;
    let finished = tokio::time::timeout(Duration::from_secs(900), child.wait_with_output())
        .await
        .map_err(|_| anyhow!("ffmpeg timed out"))??;
    if !finished.status.success() {
        let stderr = String::from_utf8_lossy(&finished.stderr);
        bail!(
            "ffmpeg failed: {}",
            stderr.lines().last().unwrap_or("unknown error")
        );
    }
    Ok(tokio::fs::read(&output).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_wav() -> Vec<u8> {
        let samples: Vec<i16> = (0..2400)
            .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
            .collect();
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&24000u32.to_le_bytes());
        wav.extend_from_slice(&48000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        wav
    }

    #[test]
    fn parses_formats_and_aliases() {
        assert_eq!(Format::parse("MP3"), Some(Format::Mp3));
        assert_eq!(Format::parse("audiobook"), Some(Format::M4b));
        assert_eq!(Format::parse("ogg"), Some(Format::Opus));
        assert_eq!(Format::parse("exe"), None);
        assert!(!Format::Pcm.needs_ffmpeg());
    }

    #[test]
    fn pcm_is_the_wav_data_chunk() {
        let wav = tiny_wav();
        let pcm = wav_to_pcm(&wav).unwrap();
        assert_eq!(pcm.len(), 4800);
        assert_eq!(&pcm[..], &wav[44..]);
        assert!(wav_to_pcm(b"not audio").is_err());
    }

    #[test]
    fn chapters_and_tags_are_escaped() {
        let doc = ffmetadata(&Metadata {
            title: "Q3 = review; #1".into(),
            chapters: vec![Chapter {
                start_ms: 0,
                end_ms: 1500,
                title: "Intro\nline".into(),
            }],
            ..Default::default()
        });
        assert!(doc.starts_with(";FFMETADATA1\n"));
        assert!(doc.contains("title=Q3 \\= review\\; \\#1"));
        assert!(doc.contains("[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1500\ntitle=Intro line"));
    }

    #[tokio::test]
    async fn mp3_and_m4b_round_trip_when_ffmpeg_is_present() {
        if !available() {
            eprintln!("ffmpeg not installed; skipping");
            return;
        }
        let mp3 = transcode(tiny_wav(), Format::Mp3, &Metadata::default())
            .await
            .unwrap();
        assert!(mp3.len() > 100);
        assert!(&mp3[0..3] == b"ID3" || mp3[0] == 0xFF);
        let meta = Metadata {
            title: "Story".into(),
            chapters: vec![
                Chapter {
                    start_ms: 0,
                    end_ms: 50,
                    title: "One".into(),
                },
                Chapter {
                    start_ms: 50,
                    end_ms: 100,
                    title: "Two".into(),
                },
            ],
            ..Default::default()
        };
        let m4b = transcode(tiny_wav(), Format::M4b, &meta).await.unwrap();
        assert_eq!(&m4b[4..8], b"ftyp");
    }
}
