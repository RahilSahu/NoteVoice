//! `notevoice` CLI — scriptable access to a local NoteVoice deployment.
//!
//! Talks to the gateway over HTTP on loopback; every request stays on the
//! machine. Useful for cron jobs, CI and MCP-less agent integrations.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};

#[derive(Parser)]
#[command(
    name = "notevoice",
    version,
    about = "Private, local-first meeting and voice intelligence",
    long_about = "NoteVoice.ai CLI. Talks only to your own gateway; audio, transcripts and \
                  models stay on your infrastructure."
)]
struct Cli {
    /// Gateway base URL.
    #[arg(long, env = "NOTEVOICE_URL", default_value = "http://127.0.0.1:17493")]
    server: String,
    /// API key (only needed when the gateway requires auth).
    #[arg(long, env = "NOTEVOICE_API_KEY", default_value = "")]
    token: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check that the gateway, engine and data directory are healthy.
    Doctor,
    /// Print system information and storage stats.
    Info,
    /// List meetings.
    Meetings {
        #[arg(long)]
        query: Option<String>,
    },
    /// Print a meeting transcript.
    Transcript { meeting_id: String },
    /// Summarise a meeting with the local model.
    Summarize {
        meeting_id: String,
        #[arg(long, default_value = "standard")]
        template: String,
    },
    /// Export a meeting transcript.
    Export {
        meeting_id: String,
        #[arg(long, default_value = "md")]
        format: String,
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Synthesise speech to a WAV file.
    Tts {
        text: String,
        #[arg(long)]
        voice: Option<String>,
        #[arg(long, default_value = "kokoro")]
        engine: String,
        #[arg(long, short, default_value = "speech.wav")]
        out: PathBuf,
    },
    /// Transcribe an audio file into a capture.
    Transcribe {
        file: PathBuf,
        #[arg(long, default_value = "whisper-base")]
        model: String,
        #[arg(long, default_value = "auto")]
        language: String,
        #[arg(long)]
        refine: bool,
    },
    /// List dictation captures.
    Captures,
    /// Search meetings and transcripts.
    Search { query: String },
    /// Manage API keys. On an organisation server name each key after its
    /// user (e.g. an email): with NOTEVOICE_ISOLATE_USERS on, the name is the
    /// identity that owns that user's meetings and voices.
    Keys {
        #[command(subcommand)]
        action: Option<KeysAction>,
    },
    /// Ask a question about one meeting (grounded, with citations).
    Chat {
        meeting_id: String,
        question: String,
    },
    /// Browse, install and manage local open-source models.
    Models {
        #[command(subcommand)]
        action: ModelsAction,
    },
    /// Offline (airplane) mode: block every download and cloud provider.
    Offline {
        /// on | off | status
        #[arg(default_value = "status")]
        state: String,
    },
    /// Show whether speech, transcription, dictation and writing help can run.
    Readiness,
    /// First-run setup: check this machine and install a starter tier.
    Setup {
        /// light | balanced | best (default: the recommended tier)
        #[arg(long)]
        tier: Option<String>,
        /// Only print the plan.
        #[arg(long)]
        dry_run: bool,
    },
    /// Push-to-talk dictation: record, transcribe, refine and paste into the
    /// focused app. Bind a key to `notevoice dictate` (or drive --listen with
    /// `start`/`stop` lines) for a global dictation hotkey.
    Dictate {
        /// Seconds to record in one-shot mode.
        #[arg(long, default_value_t = 6)]
        seconds: u64,
        /// Print the text instead of typing it into the focused window.
        #[arg(long)]
        no_paste: bool,
        /// Recorder command override; must write WAV/PCM to stdout.
        #[arg(long)]
        command: Option<String>,
        /// Read `start` / `stop` / `cancel` / `quit` lines on stdin (FIFO friendly).
        #[arg(long)]
        listen: bool,
    },
}

#[derive(Subcommand)]
enum ModelsAction {
    /// List catalogue models (filter by kind: stt, tts, llm, runtime).
    List {
        #[arg(long)]
        kind: Option<String>,
        /// Free-text filter, e.g. "hindi" or "whisper".
        #[arg(long, short)]
        query: Option<String>,
        /// Only installed models.
        #[arg(long)]
        installed: bool,
    },
    /// Download and verify a model (waits and shows progress).
    Pull {
        id: String,
        /// Queue the download and return immediately.
        #[arg(long)]
        no_wait: bool,
    },
    /// Delete a model's files (files shared with another model are kept).
    Rm { id: String },
    /// Show download jobs.
    Jobs,
    /// Cancel a download job.
    Cancel { job_id: String },
    /// Export installed models to a .nvpack for an air-gapped machine.
    Export { ids: Vec<String> },
    /// Import a .nvpack (verified against the pinned catalogue hashes).
    Import { path: PathBuf },
    /// Recognise model files in a folder (e.g. a USB stick) and install them.
    Scan {
        path: PathBuf,
        /// Copy the matches in (default: just list them).
        #[arg(long)]
        apply: bool,
    },
}

struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    fn new(server: &str, token: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(900))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            base: server.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let builder = self.http.request(method, format!("{}{}", self.base, path));
        if self.token.is_empty() {
            builder
        } else {
            builder.bearer_auth(&self.token)
        }
    }

    async fn get_json(&self, path: &str) -> Result<Value> {
        let response = self.request(reqwest::Method::GET, path).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            bail!("{status}: {body}");
        }
        serde_json::from_str(&body).with_context(|| format!("parsing response from {path}"))
    }

    async fn post_json(&self, path: &str, payload: &Value) -> Result<(reqwest::StatusCode, Value)> {
        let response = self
            .request(reqwest::Method::POST, path)
            .json(payload)
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let value = serde_json::from_str(&body).unwrap_or(Value::String(body));
        Ok((status, value))
    }
}

#[derive(Subcommand)]
enum KeysAction {
    /// List keys (default). Secrets are never returned.
    List,
    /// Create a key for a user: `notevoice keys create priya@corp.example`.
    Create {
        /// User identity, e.g. an email address.
        name: String,
        /// Comma-separated scopes: read, write or admin.
        #[arg(long, default_value = "write")]
        scope: String,
    },
    /// Revoke a key by id (see `notevoice keys`).
    Revoke { id: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let client = Client::new(&cli.server, &cli.token);

    match cli.command {
        Command::Doctor => doctor(&client).await,
        Command::Models { action } => models(&client, action).await,
        Command::Offline { state } => offline(&client, &state).await,
        Command::Readiness => readiness(&client).await,
        Command::Setup { tier, dry_run } => setup(&client, tier, dry_run).await,
        Command::Info => {
            let info = client.get_json("/api/v1/system/info").await?;
            println!("{}", serde_json::to_string_pretty(&info)?);
            Ok(())
        }
        Command::Meetings { query } => {
            let path = match query {
                Some(q) => format!("/api/v1/meetings?query={}", urlencode(&q)),
                None => "/api/v1/meetings".to_string(),
            };
            let value = client.get_json(&path).await?;
            let meetings = value
                .get("meetings")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if meetings.is_empty() {
                println!("no meetings yet");
            }
            for meeting in meetings {
                println!(
                    "{}\t{}\t{}\t{} min",
                    meeting.get("id").and_then(Value::as_str).unwrap_or("-"),
                    meeting
                        .get("started_at")
                        .and_then(Value::as_str)
                        .unwrap_or("-"),
                    meeting.get("title").and_then(Value::as_str).unwrap_or("-"),
                    meeting
                        .get("duration_ms")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        / 60_000
                );
            }
            Ok(())
        }
        Command::Transcript { meeting_id } => {
            let value = client
                .get_json(&format!("/api/v1/meetings/{meeting_id}/segments"))
                .await?;
            for segment in value
                .get("segments")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let start = segment.get("start_ms").and_then(Value::as_i64).unwrap_or(0);
                println!(
                    "[{:02}:{:02}] {}: {}",
                    start / 60_000,
                    (start % 60_000) / 1000,
                    segment
                        .get("speaker")
                        .and_then(Value::as_str)
                        .unwrap_or("Speaker"),
                    segment.get("text").and_then(Value::as_str).unwrap_or("")
                );
            }
            Ok(())
        }
        Command::Summarize {
            meeting_id,
            template,
        } => {
            let (status, value) = client
                .post_json(
                    &format!("/api/v1/meetings/{meeting_id}/summarize"),
                    &json!({ "template": template }),
                )
                .await?;
            if !status.is_success() {
                bail!("summarize failed: {}", value);
            }
            println!(
                "{}",
                value
                    .get("content_md")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            );
            if let Some(actions) = value.get("actions").and_then(Value::as_array) {
                if !actions.is_empty() {
                    println!("\nAction items:");
                    for action in actions {
                        println!(
                            "  - {}: {}",
                            action.get("owner").and_then(Value::as_str).unwrap_or("-"),
                            action.get("task").and_then(Value::as_str).unwrap_or("-")
                        );
                    }
                }
            }
            Ok(())
        }
        Command::Export {
            meeting_id,
            format,
            out,
        } => {
            let response = client
                .request(
                    reqwest::Method::GET,
                    &format!("/api/v1/meetings/{meeting_id}/export?format={format}"),
                )
                .send()
                .await?;
            if !response.status().is_success() {
                bail!(
                    "export failed: {}",
                    response.text().await.unwrap_or_default()
                );
            }
            let body = response.bytes().await?;
            match out {
                Some(path) => {
                    std::fs::write(&path, &body)?;
                    println!("wrote {}", path.display());
                }
                None => print!("{}", String::from_utf8_lossy(&body)),
            }
            Ok(())
        }
        Command::Tts {
            text,
            voice,
            engine,
            out,
        } => {
            let payload = json!({ "text": text, "voice_id": voice, "engine": engine });
            let (status, value) = client.post_json("/api/v1/tts", &payload).await?;
            if !status.is_success() {
                bail!("tts request failed: {value}");
            }
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .context("gateway did not return a generation id")?
                .to_string();
            println!("queued generation {id}");

            for _ in 0..240 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let current = client
                    .get_json(&format!("/api/v1/generations/{id}"))
                    .await?;
                match current.get("status").and_then(Value::as_str) {
                    Some("completed") => {
                        let audio = client
                            .request(
                                reqwest::Method::GET,
                                &format!("/api/v1/generations/{id}/audio"),
                            )
                            .send()
                            .await?;
                        if !audio.status().is_success() {
                            bail!("audio fetch failed: {}", audio.status());
                        }
                        std::fs::write(&out, audio.bytes().await?)?;
                        println!("wrote {}", out.display());
                        return Ok(());
                    }
                    Some("failed") => {
                        bail!(
                            "generation failed: {}",
                            current
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown")
                        );
                    }
                    _ => {}
                }
            }
            bail!("timed out waiting for the generation")
        }
        Command::Transcribe {
            file,
            model,
            language,
            refine,
        } => {
            let bytes = std::fs::read(&file)?;
            let part = reqwest::multipart::Part::bytes(bytes)
                .file_name(
                    file.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "audio.wav".into()),
                )
                .mime_str("audio/wav")?;
            let form = reqwest::multipart::Form::new()
                .part("audio", part)
                .text("model", model)
                .text("language", language)
                .text("refine", if refine { "true" } else { "false" });
            let response = client
                .request(reqwest::Method::POST, "/api/v1/transcribe")
                .multipart(form)
                .send()
                .await?;
            let status = response.status();
            let body: Value = response.json().await.unwrap_or(Value::Null);
            if !status.is_success() {
                bail!("transcription failed: {body}");
            }
            println!(
                "{}",
                body.get("transcript")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            );
            if let Some(refined) = body.get("refined").and_then(Value::as_str) {
                if !refined.is_empty() {
                    println!("\nrefined:\n{refined}");
                }
            }
            Ok(())
        }
        Command::Captures => {
            let value = client.get_json("/api/v1/captures").await?;
            for capture in value
                .get("captures")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                println!(
                    "{}\t{}\t{}",
                    capture
                        .get("created_at")
                        .and_then(Value::as_str)
                        .unwrap_or("-"),
                    capture
                        .get("stt_model")
                        .and_then(Value::as_str)
                        .unwrap_or("-"),
                    capture
                        .get("transcript")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                );
            }
            Ok(())
        }
        Command::Search { query } => {
            let value = client
                .get_json(&format!("/api/v1/search?q={}", urlencode(&query)))
                .await?;
            for hit in value
                .get("hits")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                println!(
                    "{}\t{}\t{}",
                    hit.get("kind").and_then(Value::as_str).unwrap_or("-"),
                    hit.get("title").and_then(Value::as_str).unwrap_or("-"),
                    hit.get("snippet").and_then(Value::as_str).unwrap_or("")
                );
            }
            Ok(())
        }
        Command::Chat {
            meeting_id,
            question,
        } => {
            let (status, value) = client
                .post_json(
                    &format!("/api/v1/meetings/{meeting_id}/chat"),
                    &json!({ "question": question }),
                )
                .await?;
            if !status.is_success() {
                bail!("chat failed: {value}");
            }
            println!(
                "{}\n",
                value
                    .get("answer")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            );
            if let Some(citations) = value.get("citations").and_then(Value::as_array) {
                for citation in citations {
                    println!(
                        "  [{}] {}",
                        citation.get("index").and_then(Value::as_i64).unwrap_or(0),
                        citation.get("text").and_then(Value::as_str).unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        Command::Dictate {
            seconds,
            no_paste,
            command,
            listen,
        } => dictate(&client, seconds, no_paste, command.as_deref(), listen).await,
        Command::Keys {
            action: Some(KeysAction::Create { name, scope }),
        } => {
            let scopes: Vec<String> = scope
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let (status, body) = client
                .post_json(
                    "/api/v1/keys",
                    &serde_json::json!({ "name": name, "scopes": scopes }),
                )
                .await?;
            if !status.is_success() {
                bail!("{status}: {body}");
            }
            println!(
                "Created key '{}' ({}). Give this secret to its user — it is shown only once:\n\n  {}\n",
                s(&body["key"], "name"),
                scopes.join(","),
                s(&body, "secret")
            );
            Ok(())
        }
        Command::Keys {
            action: Some(KeysAction::Revoke { id }),
        } => {
            let response = client
                .request(
                    reqwest::Method::DELETE,
                    &format!("/api/v1/keys/{}", urlencode(&id)),
                )
                .send()
                .await?;
            let status = response.status();
            if !status.is_success() {
                bail!("{status}: {}", response.text().await.unwrap_or_default());
            }
            println!(
                "Revoked key {id}. The user's data stays; a new key with the same name regains it."
            );
            Ok(())
        }
        Command::Keys { action: _ } => {
            let value = client.get_json("/api/v1/keys").await?;
            for key in value
                .get("keys")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                println!(
                    "{}\t{}\t{}\t{}",
                    key.get("id").and_then(Value::as_str).unwrap_or("-"),
                    key.get("name").and_then(Value::as_str).unwrap_or("-"),
                    key.get("scopes").map(|s| s.to_string()).unwrap_or_default(),
                    key.get("last_used_at")
                        .and_then(Value::as_str)
                        .unwrap_or("never")
                );
            }
            Ok(())
        }
    }
}

async fn doctor(client: &Client) -> Result<()> {
    println!("NoteVoice doctor");
    let health = client.get_json("/healthz?deep=true").await?;
    let engine_ok = health
        .pointer("/engine/reachable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    println!(
        "  gateway: ok (v{})",
        health.get("version").and_then(Value::as_str).unwrap_or("?")
    );
    println!(
        "  engine:  {}",
        if engine_ok {
            "reachable"
        } else {
            "unreachable — start the Python engine"
        }
    );
    if let Some(detail) = health.pointer("/engine/detail") {
        println!(
            "           {}",
            serde_json::to_string(detail).unwrap_or_default()
        );
    }
    match client.get_json("/api/v1/system/info").await {
        Ok(info) => {
            println!(
                "  data:    {}",
                info.get("data_dir").and_then(Value::as_str).unwrap_or("?")
            );
            println!(
                "  auth:    {}",
                if info
                    .get("require_auth")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    "required"
                } else {
                    "loopback trust"
                }
            );
            println!(
                "  telemetry: {}",
                info.get("telemetry")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            );
        }
        Err(error) => println!("  data:    unavailable ({error})"),
    }
    if !engine_ok {
        anyhow::bail!("engine is not reachable — see docs/DEPLOYMENT.md");
    }
    println!("\nall systems nominal");
    Ok(())
}

struct Recorder {
    child: std::process::Child,
    path: PathBuf,
}

impl Recorder {
    fn start(override_command: Option<&str>) -> Result<Self> {
        let path = std::env::temp_dir().join(format!(
            "notevoice-dictation-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ));
        let command = match override_command {
            Some(command) => command.to_string(),
            None => default_recorder(&path)?,
        };
        let mut child = shell_command(&command)
            .stdout(std::process::Stdio::from(std::fs::File::create(&path)?))
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("starting the recorder")?;
        // A recorder that exits immediately means no microphone/loopback.
        std::thread::sleep(Duration::from_millis(120));
        if let Ok(Some(status)) = child.try_wait() {
            bail!("recorder exited immediately ({status}); check your audio server");
        }
        Ok(Self { child, path })
    }

    fn stop(mut self) -> Result<PathBuf> {
        let _ = self.child.kill();
        let _ = self.child.wait();
        Ok(self.path)
    }
}

/// Runs a recorder command line through the platform shell: `cmd /C` on
/// Windows (with no console window) and `sh -c` everywhere else.
fn shell_command(command_line: &str) -> std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = std::process::Command::new("cmd");
        command
            .arg("/C")
            .arg(command_line)
            .creation_flags(CREATE_NO_WINDOW);
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = std::process::Command::new("sh");
        command.arg("-c").arg(command_line);
        command
    }
}

/// Quotes a path for the platform shell so spaces and parentheses survive.
fn quote_path(path: &std::path::Path) -> String {
    let shown = path.display().to_string();
    if cfg!(windows) {
        format!("\"{shown}\"")
    } else {
        format!("'{shown}'")
    }
}

fn default_recorder(path: &std::path::Path) -> Result<String> {
    let quoted = quote_path(path);
    #[cfg(target_os = "linux")]
    {
        if command_exists("parec") {
            return Ok(format!(
                "parec --format=s16le --rate=16000 --channels=1 --file-format=wav > {quoted}"
            ));
        }
        if command_exists("arecord") {
            return Ok(format!(
                "arecord -q -f S16_LE -r 16000 -c 1 -t wav > {quoted}"
            ));
        }
        bail!("no recorder found (install parec or arecord, or pass --command)")
    }
    #[cfg(target_os = "macos")]
    {
        if command_exists("ffmpeg") {
            return Ok(format!(
                "ffmpeg -nostdin -loglevel error -f avfoundation -i ':1' -ac 1 -ar 16000 -y {quoted}"
            ));
        }
        bail!("ffmpeg is required for dictation on macOS (brew install ffmpeg)")
    }
    #[cfg(windows)]
    {
        // Windows has no command-line microphone recorder. ffmpeg can open a
        // DirectShow capture device, so the first audio device it lists is used
        // by default; everything else needs --command.
        if command_exists("ffmpeg") {
            if let Some(device) = first_dshow_audio_device().unwrap_or(None) {
                return Ok(format!(
                    "ffmpeg -nostdin -loglevel error -f dshow -i audio=\"{device}\" -ac 1 -ar 16000 -y {quoted}"
                ));
            }
        }
        bail!(
            "no Windows recorder found: install ffmpeg (winget install Gyan.FFmpeg) so the \
             default microphone is captured, or pass --command with a recorder that writes \
             16 kHz mono WAV"
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = quoted;
        bail!("dictation capture is not bundled on this OS; pass --command with a recorder")
    }
}

/// Picks the first audio device out of ffmpeg's DirectShow device listing, e.g.
/// `[dshow @ 0000] "Microphone (Realtek(R) Audio)" (audio)`.
#[cfg(any(windows, test))]
fn parse_dshow_audio_device(listing: &str) -> Option<String> {
    for line in listing.lines() {
        if !line.contains("(audio)") {
            continue;
        }
        let Some(open) = line.find('"') else {
            continue;
        };
        let rest = &line[open + 1..];
        let Some(close) = rest.find('"') else {
            continue;
        };
        let name = rest[..close].trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

#[cfg(windows)]
fn first_dshow_audio_device() -> Result<Option<String>> {
    let output = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .context("listing DirectShow audio devices with ffmpeg")?;
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(parse_dshow_audio_device(&text))
}

fn command_exists(name: &str) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        return std::process::Command::new("where")
            .arg(name)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("command -v {name} >/dev/null 2>&1"))
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

async fn transcribe_recording(client: &Client, path: &std::path::Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 1000 {
        bail!("recording is empty — check that the microphone is not muted");
    }
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name("dictation.wav")
        .mime_str("audio/wav")?;
    let form = reqwest::multipart::Form::new()
        .part("audio", part)
        .text("refine", "true")
        .text("language", "auto");
    let response = client
        .request(reqwest::Method::POST, "/api/v1/transcribe")
        .multipart(form)
        .send()
        .await?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("transcription failed: {body}");
    }
    let refined = body
        .get("refined")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let plain = body
        .get("transcript")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    Ok(if refined.is_empty() {
        plain.to_string()
    } else {
        refined.to_string()
    })
}

/// Types text into the focused application. Every backend is an argv spawn, so
/// dictated text is never interpreted by a shell.
fn paste_text(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        if command_exists("wtype") {
            let status = std::process::Command::new("wtype")
                .arg("--")
                .arg(text)
                .status()?;
            if status.success() {
                return Ok(());
            }
        }
        if command_exists("xdotool") {
            let status = std::process::Command::new("xdotool")
                .args(["type", "--clearmodifiers", "--delay", "1", "--"])
                .arg(text)
                .status()?;
            if status.success() {
                return Ok(());
            }
        }
        bail!("no paste backend: install wtype (Wayland) or xdotool (X11), or use --no-paste");
    }
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        let mut copy = std::process::Command::new("pbcopy")
            .stdin(std::process::Stdio::piped())
            .spawn()?;
        if let Some(stdin) = copy.stdin.as_mut() {
            stdin.write_all(text.as_bytes())?;
        }
        copy.wait()?;
        let script = "tell application \"System Events\" to keystroke \"v\" using command down";
        let status = std::process::Command::new("osascript")
            .args(["-e", script])
            .status()?;
        if !status.success() {
            bail!("paste failed — grant Accessibility permission to your terminal");
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        use std::io::Write;
        let mut copy = std::process::Command::new("clip")
            .stdin(std::process::Stdio::piped())
            .spawn()?;
        if let Some(stdin) = copy.stdin.as_mut() {
            stdin.write_all(text.as_bytes())?;
        }
        copy.wait()?;
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                "$w=New-Object -ComObject wscript.shell;$w.SendKeys('^v')",
            ])
            .status()?;
        Ok(())
    }
}

async fn dictate(
    client: &Client,
    seconds: u64,
    no_paste: bool,
    command: Option<&str>,
    listen: bool,
) -> Result<()> {
    use std::io::BufRead;

    let deliver = |text: &str| -> Result<()> {
        if no_paste {
            println!("{text}");
            Ok(())
        } else {
            paste_text(text).or_else(|error| {
                println!("{text}");
                eprintln!("paste unavailable ({error}); printed instead");
                Ok(())
            })
        }
    };

    if listen {
        eprintln!(
            "dictation daemon ready: write 'start' and 'stop' to this process (FIFO or hotkey bind).\n\
             Example: mkfifo /tmp/notevoice-dictate && notevoice dictate --listen < /tmp/notevoice-dictate\n\
             then: echo start > /tmp/notevoice-dictate ; echo stop > /tmp/notevoice-dictate"
        );
        let stdin = std::io::stdin();
        let mut recorder: Option<Recorder> = None;
        for line in stdin.lock().lines() {
            let action = line?.trim().to_lowercase();
            match action.as_str() {
                "start" | "record" => {
                    if recorder.is_none() {
                        recorder = Some(Recorder::start(command)?);
                    }
                }
                "stop" | "finish" => {
                    if let Some(active) = recorder.take() {
                        let path = active.stop()?;
                        match transcribe_recording(client, &path).await {
                            Ok(text) if !text.is_empty() => deliver(&text)?,
                            Ok(_) => eprintln!("(nothing recognised)"),
                            Err(error) => eprintln!("dictation failed: {error}"),
                        }
                        std::fs::remove_file(&path).ok();
                    }
                }
                "cancel" => {
                    if let Some(active) = recorder.take() {
                        let path = active.stop()?;
                        std::fs::remove_file(path).ok();
                    }
                }
                "quit" | "exit" => break,
                "" => {}
                other => eprintln!("unknown action '{other}' (start|stop|cancel|quit)"),
            }
        }
        if let Some(active) = recorder.take() {
            active.stop().ok();
        }
        return Ok(());
    }

    let recorder = Recorder::start(command)?;
    eprintln!("recording for {seconds}s…");
    tokio::time::sleep(Duration::from_secs(seconds.max(1))).await;
    let path = recorder.stop()?;
    let result = transcribe_recording(client, &path).await;
    std::fs::remove_file(&path).ok();
    let text = result?;
    if text.is_empty() {
        eprintln!("(nothing recognised)");
        return Ok(());
    }
    deliver(&text)
}

fn urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

// ------------------------------------------------------------- model hub --

fn human_bytes(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

async fn models(client: &Client, action: ModelsAction) -> Result<()> {
    match action {
        ModelsAction::List {
            kind,
            query,
            installed,
        } => {
            let path = format!(
                "/api/v1/hub/catalog?kind={}&q={}&installed={installed}",
                urlencode(kind.as_deref().unwrap_or("")),
                urlencode(query.as_deref().unwrap_or(""))
            );
            let value = client.get_json(&path).await?;
            let models = value
                .get("models")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            println!(
                "{:<34} {:<8} {:<10} {:>9}  {:<14} NAME",
                "ID", "KIND", "STATE", "SIZE", "LICENCE"
            );
            for model in &models {
                let state = s(model, "state");
                let mark = match state {
                    "installed" => "✓ installed",
                    "manual" => "✓ manual",
                    "partial" => "… partial",
                    _ => "",
                };
                let commercial = if model.get("commercial") == Some(&Value::Bool(false)) {
                    " (NC)"
                } else {
                    ""
                };
                println!(
                    "{:<34} {:<8} {:<10} {:>9}  {:<14} {}",
                    s(model, "id"),
                    s(model, "kind"),
                    mark,
                    human_bytes(model.get("size_bytes").and_then(Value::as_u64).unwrap_or(0)),
                    format!("{}{commercial}", s(model, "license")),
                    s(model, "name")
                );
            }
            let policy = value.get("policy").cloned().unwrap_or(Value::Null);
            println!(
                "\n{} models · offline mode {} · models in {}",
                models.len(),
                if policy.get("offline") == Some(&Value::Bool(true)) {
                    "ON"
                } else {
                    "off"
                },
                value.get("disk").map(|d| s(d, "models_dir")).unwrap_or("")
            );
            Ok(())
        }
        ModelsAction::Pull { id, no_wait } => {
            let (status, value) = client
                .post_json("/api/v1/hub/install", &json!({ "id": id }))
                .await?;
            if !status.is_success() {
                bail!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("install refused")
                );
            }
            let job_id = value
                .pointer("/job/id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if no_wait {
                println!("queued {id} (job {job_id})");
                return Ok(());
            }
            wait_for_job(client, &job_id, &id).await
        }
        ModelsAction::Rm { id } => {
            let response = client
                .request(reqwest::Method::DELETE, &format!("/api/v1/hub/models/{id}"))
                .send()
                .await?;
            let status = response.status();
            let value: Value = response.json().await.unwrap_or(Value::Null);
            if !status.is_success() {
                bail!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("delete failed")
                );
            }
            println!(
                "removed {id} ({} freed)",
                human_bytes(
                    value
                        .get("freed_bytes")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                )
            );
            Ok(())
        }
        ModelsAction::Jobs => {
            let value = client.get_json("/api/v1/hub/jobs").await?;
            for job in value
                .get("jobs")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                println!(
                    "{}  {:<32} {:<10} {:>5.1}%  {}",
                    s(&job, "id"),
                    s(&job, "model_id"),
                    s(&job, "state"),
                    job.get("percent").and_then(Value::as_f64).unwrap_or(0.0),
                    s(&job, "error")
                );
            }
            Ok(())
        }
        ModelsAction::Cancel { job_id } => {
            let response = client
                .request(
                    reqwest::Method::DELETE,
                    &format!("/api/v1/hub/jobs/{job_id}"),
                )
                .send()
                .await?;
            if !response.status().is_success() {
                bail!("cancel failed: {}", response.status());
            }
            println!("cancelled {job_id}");
            Ok(())
        }
        ModelsAction::Export { ids } => {
            let (status, value) = client
                .post_json("/api/v1/hub/packs/export", &json!({ "ids": ids }))
                .await?;
            if !status.is_success() {
                bail!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("export failed")
                );
            }
            println!(
                "wrote {} ({})",
                s(&value, "path"),
                human_bytes(value.get("bytes").and_then(Value::as_u64).unwrap_or(0))
            );
            Ok(())
        }
        ModelsAction::Import { path } => {
            let path =
                std::fs::canonicalize(&path).with_context(|| format!("{}", path.display()))?;
            let (status, value) = client
                .post_json(
                    "/api/v1/hub/packs/import",
                    &json!({ "path": path.to_string_lossy() }),
                )
                .await?;
            if !status.is_success() {
                bail!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("import failed")
                );
            }
            println!(
                "imported: {}",
                value.get("imported").cloned().unwrap_or(Value::Null)
            );
            Ok(())
        }
        ModelsAction::Scan { path, apply } => {
            let path =
                std::fs::canonicalize(&path).with_context(|| format!("{}", path.display()))?;
            let (status, value) = client
                .post_json(
                    "/api/v1/hub/scan",
                    &json!({ "path": path.to_string_lossy(), "apply": apply }),
                )
                .await?;
            if !status.is_success() {
                bail!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("scan failed")
                );
            }
            for item in value
                .get("matches")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                println!("{:<34} {}", s(&item, "model"), s(&item, "found"));
            }
            if apply {
                println!(
                    "installed: {}",
                    value.get("installed").cloned().unwrap_or(Value::Null)
                );
            } else {
                println!("(dry run — add --apply to copy the matches in)");
            }
            Ok(())
        }
    }
}

async fn wait_for_job(client: &Client, job_id: &str, label: &str) -> Result<()> {
    loop {
        let value = client
            .get_json(&format!("/api/v1/hub/jobs/{job_id}"))
            .await?;
        let job = value.get("job").cloned().unwrap_or(Value::Null);
        let state = s(&job, "state").to_string();
        let percent = job.get("percent").and_then(Value::as_f64).unwrap_or(0.0);
        let speed = job.get("speed_bps").and_then(Value::as_u64).unwrap_or(0);
        eprint!(
            "\r{label}: {state:<10} {percent:>5.1}%  {}/s          ",
            human_bytes(speed)
        );
        match state.as_str() {
            "done" => {
                eprintln!("\r{label}: installed and verified                         ");
                return Ok(());
            }
            "failed" | "cancelled" => {
                eprintln!();
                bail!("{label}: {state}: {}", s(&job, "error"));
            }
            _ => tokio::time::sleep(Duration::from_millis(700)).await,
        }
    }
}

async fn offline(client: &Client, state: &str) -> Result<()> {
    let value = match state {
        "on" | "off" => {
            let (status, value) = client
                .post_json("/api/v1/hub/policy", &json!({ "offline": state == "on" }))
                .await?;
            if !status.is_success() {
                bail!(
                    "{}",
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("refused")
                );
            }
            value
        }
        "status" => client.get_json("/api/v1/hub/policy").await?,
        other => bail!("expected on, off or status, got '{other}'"),
    };
    let on = value.get("offline") == Some(&Value::Bool(true));
    println!(
        "offline mode: {}{}",
        if on {
            "ON — no downloads, no cloud providers"
        } else {
            "off"
        },
        if value.get("offline_locked") == Some(&Value::Bool(true)) {
            " (locked by NOTEVOICE_OFFLINE)"
        } else {
            ""
        }
    );
    Ok(())
}

async fn readiness(client: &Client) -> Result<()> {
    let value = client.get_json("/api/v1/readiness").await?;
    if value.get("engine_running") == Some(&Value::Bool(false)) {
        bail!("the NoteVoice engine isn't running");
    }
    for name in ["speech", "transcription", "dictation", "writing"] {
        let Some(cap) = value.pointer(&format!("/capabilities/{name}")) else {
            continue;
        };
        let state = s(cap, "state");
        let icon = if state == "ready" { "✓" } else { "•" };
        let fix = cap
            .get("fix")
            .and_then(|f| f.get("install"))
            .and_then(Value::as_str)
            .map(|id| format!("  → notevoice models pull {id}"))
            .unwrap_or_default();
        println!("{icon} {name:<14} {state:<15} {}{fix}", s(cap, "engine"));
    }
    Ok(())
}

async fn setup(client: &Client, tier: Option<String>, dry_run: bool) -> Result<()> {
    let check = client.get_json("/api/v1/hub/system").await?;
    let chosen = tier.unwrap_or_else(|| s(&check, "recommended_tier").to_string());
    let plan = check
        .pointer(&format!("/tiers/{chosen}"))
        .cloned()
        .with_context(|| format!("unknown tier '{chosen}' (light, balanced or best)"))?;
    println!(
        "{} · {} cores · {} RAM · GPU: {} · free disk {}",
        s(&check, "os"),
        check.get("cpu_cores").and_then(Value::as_u64).unwrap_or(0),
        human_bytes(check.get("ram_mb").and_then(Value::as_u64).unwrap_or(0) * 1_000_000),
        check
            .pointer("/gpu/kind")
            .and_then(Value::as_str)
            .unwrap_or("cpu"),
        human_bytes(
            check
                .pointer("/disk/disk_free_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0)
        )
    );
    println!(
        "tier: {} — {} (download {})",
        s(&plan, "label"),
        s(&plan, "summary"),
        human_bytes(
            plan.get("download_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0)
        )
    );
    if let Some(reason) = plan
        .get("disabled_reason")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    {
        bail!("this tier can't be installed here: {reason}");
    }
    let installed: Vec<String> = plan
        .get("installed")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    for id in plan
        .get("models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let id = id.as_str().unwrap_or("").to_string();
        if installed.contains(&id) {
            println!("  ✓ {id} (already installed)");
            continue;
        }
        if dry_run {
            println!("  · {id}");
            continue;
        }
        let (status, value) = client
            .post_json("/api/v1/hub/install", &json!({ "id": id }))
            .await?;
        if !status.is_success() {
            bail!(
                "{id}: {}",
                value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("refused")
            );
        }
        let job_id = value
            .pointer("/job/id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        wait_for_job(client, &job_id, &id).await?;
    }
    if !dry_run {
        let _ = client
            .request(reqwest::Method::PATCH, "/api/v1/settings")
            .json(&json!({ "values": { "setup.completed": "true", "setup.tier": chosen } }))
            .send()
            .await;
        println!("setup complete — run `notevoice readiness` to confirm");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_first_directshow_audio_device() {
        let listing = "[dshow @ 000001] \"Webcam C920\" (video)\n\
                       [dshow @ 000001]   \"Microphone (Realtek(R) Audio)\" (audio)\n\
                       [dshow @ 000001]   \"Stereo Mix (Realtek(R) Audio)\" (audio)\n";
        assert_eq!(
            parse_dshow_audio_device(listing).as_deref(),
            Some("Microphone (Realtek(R) Audio)")
        );
    }

    #[test]
    fn ignores_a_listing_with_no_audio_devices() {
        assert_eq!(
            parse_dshow_audio_device("[dshow @ 1] \"Cam\" (video)"),
            None
        );
        assert_eq!(parse_dshow_audio_device(""), None);
    }

    #[test]
    fn quotes_paths_for_the_platform_shell() {
        let quoted = quote_path(std::path::Path::new("/tmp/a b.wav"));
        if cfg!(windows) {
            assert_eq!(quoted, "\"/tmp/a b.wav\"");
        } else {
            assert_eq!(quoted, "'/tmp/a b.wav'");
        }
    }
}
