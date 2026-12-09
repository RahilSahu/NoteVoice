//! Runtime configuration. Environment driven so a company can deploy the
//! stack with plain systemd / Docker secrets and no config files that might
//! leak credentials into a repository.

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Settings {
    /// Address the gateway binds to. Defaults to loopback: on-device privacy
    /// is the default posture, exposing the API is an explicit opt-in.
    pub bind: String,
    pub data_dir: PathBuf,
    pub engine_url: String,
    pub engine_token: String,
    /// When true every API call must present a valid key.
    pub require_auth: bool,
    /// Bootstrap key, hashed on startup. Empty means "no bootstrap key".
    pub api_key: String,
    /// Comma separated list of extra keys in `name:secret:scope|scope` form.
    pub api_keys: String,
    pub cors_origins: Vec<String>,
    /// Extra `Host` names (besides localhost, 127.0.0.1 and [::1]) under
    /// which loopback requests are trusted without a key — set it when a
    /// reverse proxy on the same machine forwards its own host name.
    pub allowed_hosts: Vec<String>,
    /// Organisation servers: each API key (named after its user) sees only
    /// the meetings, captures, voices, stories, calendar and dubs it created.
    /// Admin keys see everything. Off by default for single-user installs.
    pub isolate_users: bool,
    /// Reverse proxies (IPs or CIDRs) whose `X-Forwarded-For` is believed for
    /// the client address used in login throttling and logs.
    pub trusted_proxies: Vec<String>,
    pub default_tts_engine: String,
    pub default_stt_model: String,
    pub default_summary_provider: String,
    pub max_upload_mb: usize,
    /// Wall-clock budget for one API request. 0 disables the deadline (SSE is
    /// always exempt, because a progress stream is meant to stay open).
    pub request_timeout_secs: u64,
    /// Days to keep transcripts/audio. 0 keeps everything.
    pub retention_days: u64,
    pub telemetry: bool,
    pub ui_dir: PathBuf,
    /// Webhook sinks (`NOTEVOICE_WEBHOOK_URLS`, comma-separated http/https
    /// URLs; loopback/LAN allowed because NoteVoice is local-first).
    pub webhook_urls: Vec<String>,
    /// Optional HMAC-SHA256 secret for `X-NoteVoice-Signature`
    /// (`NOTEVOICE_WEBHOOK_SECRET`). Empty disables signing.
    pub webhook_secret: String,
}

impl Settings {
    pub fn from_env() -> Self {
        let data_dir = env_path("NOTEVOICE_DATA_DIR", default_data_dir());
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ui_dir = env_path("NOTEVOICE_UI_DIR", root.join("ui"));

        Self {
            bind: env_str("NOTEVOICE_BIND", "127.0.0.1:17493"),
            data_dir,
            engine_url: env_str("NOTEVOICE_ENGINE_URL", "http://127.0.0.1:17494"),
            engine_token: env_str("NOTEVOICE_ENGINE_TOKEN", ""),
            require_auth: env_bool("NOTEVOICE_REQUIRE_AUTH", false),
            api_key: env_str("NOTEVOICE_API_KEY", ""),
            api_keys: env_str("NOTEVOICE_API_KEYS", ""),
            cors_origins: env_str("NOTEVOICE_CORS_ORIGINS", "")
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            isolate_users: env_bool("NOTEVOICE_ISOLATE_USERS", false),
            trusted_proxies: env_str("NOTEVOICE_TRUSTED_PROXIES", "")
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            allowed_hosts: env_str("NOTEVOICE_ALLOWED_HOSTS", "")
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
            default_tts_engine: env_str("NOTEVOICE_TTS_ENGINE", "kokoro"),
            default_stt_model: env_str("NOTEVOICE_STT_MODEL", "whisper-base"),
            default_summary_provider: env_str("NOTEVOICE_SUMMARY_PROVIDER", "local"),
            max_upload_mb: env_str("NOTEVOICE_MAX_UPLOAD_MB", "512")
                .parse()
                .unwrap_or(512),
            request_timeout_secs: env_str("NOTEVOICE_REQUEST_TIMEOUT_SECS", "600")
                .parse()
                .unwrap_or(600),
            retention_days: env_str("NOTEVOICE_RETENTION_DAYS", "0")
                .parse()
                .unwrap_or(0),
            telemetry: env_bool("NOTEVOICE_TELEMETRY", false),
            ui_dir,
            webhook_urls: crate::webhooks::parse_webhook_urls(&env_str(
                "NOTEVOICE_WEBHOOK_URLS",
                "",
            )),
            webhook_secret: env_str("NOTEVOICE_WEBHOOK_SECRET", ""),
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("notevoice.db")
    }

    pub fn audio_dir(&self) -> PathBuf {
        self.data_dir.join("audio")
    }

    pub fn recordings_dir(&self) -> PathBuf {
        self.data_dir.join("recordings")
    }

    pub fn voice_samples_dir(&self) -> PathBuf {
        self.data_dir.join("voices")
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(self.audio_dir())?;
        std::fs::create_dir_all(self.recordings_dir())?;
        std::fs::create_dir_all(self.voice_samples_dir())?;
        Ok(())
    }

    /// Keys configured through the environment, as (name, secret, scopes).
    pub fn bootstrap_keys(&self) -> Vec<(String, String, Vec<String>)> {
        let mut keys = Vec::new();
        if !self.api_key.trim().is_empty() {
            keys.push((
                "bootstrap".to_string(),
                self.api_key.trim().to_string(),
                vec!["*".to_string()],
            ));
        }
        for entry in self.api_keys.split(',').filter(|s| !s.trim().is_empty()) {
            let mut parts = entry.trim().splitn(3, ':');
            let name = parts.next().unwrap_or("key").trim().to_string();
            let secret = parts.next().unwrap_or("").trim().to_string();
            let scopes = parts.next().unwrap_or("*");
            if secret.is_empty() {
                continue;
            }
            keys.push((
                name,
                secret,
                scopes
                    .split('|')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
            ));
        }
        keys
    }
}

fn env_str(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => default,
    }
}

fn env_path(key: &str, default: PathBuf) -> PathBuf {
    match std::env::var(key) {
        Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
        _ => default,
    }
}

fn default_data_dir() -> PathBuf {
    // Windows has no HOME/XDG: per-user application data lives in LOCALAPPDATA
    // (or APPDATA for roaming profiles).
    if cfg!(windows) {
        for key in ["LOCALAPPDATA", "APPDATA"] {
            if let Ok(dir) = std::env::var(key) {
                if !dir.trim().is_empty() {
                    return PathBuf::from(dir).join("NoteVoice");
                }
            }
        }
    }
    if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir).join("notevoice");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".local/share/notevoice");
        }
    }
    PathBuf::from("./data")
}
