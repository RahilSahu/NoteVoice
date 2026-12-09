//! The Python inference engine as a managed child process.
//!
//! Resolution order for the command:
//! 1. `NOTEVOICE_ENGINE_CMD` (whitespace-separated argv, for development),
//! 2. a bundled embedded Python in the app's resources, `engine/python[.exe]`
//!    (the Windows build: `scripts/build-windows-engine.py`),
//! 3. the bundled sidecar `notevoice-engine[.exe]` next to this executable
//!    (a PyInstaller build, used for Linux and macOS),
//! 4. `python3 -m notevoice_engine` from the repository's `engine/.venv`
//!    when running from a source checkout.
//!
//! The engine binds 127.0.0.1 on a random free port and requires a fresh
//! random token, so no other local process can drive it.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Engine {
    child: Mutex<Option<Child>>,
    pub port: u16,
    pub token: String,
}

pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("operating system randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn free_port(preferred: u16) -> u16 {
    if preferred != 0 && TcpListener::bind(("127.0.0.1", preferred)).is_ok() {
        return preferred;
    }
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .unwrap_or(17494)
}

fn source_checkout() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../engine");
    root.join("notevoice_engine").is_dir().then_some(root)
}

fn command(resources: Option<&Path>) -> Command {
    if let Ok(raw) = std::env::var("NOTEVOICE_ENGINE_CMD") {
        let mut parts = raw.split_whitespace();
        if let Some(program) = parts.next() {
            let mut command = Command::new(program);
            command.args(parts);
            return command;
        }
    }
    // Debug builds run from a checkout: its venv beats the placeholder sidecar.
    if cfg!(debug_assertions) {
        if let Some(root) = source_checkout() {
            let python = if cfg!(windows) {
                root.join(".venv/Scripts/python.exe")
            } else {
                root.join(".venv/bin/python")
            };
            if python.is_file() {
                let mut command = Command::new(python);
                command.args(["-m", "notevoice_engine"]).current_dir(root);
                return command;
            }
        }
    }
    if let Some(resources) = resources {
        let python = resources.join("engine").join(if cfg!(windows) {
            "python.exe"
        } else {
            "bin/python3"
        });
        if python.is_file() {
            let mut command = Command::new(python);
            command
                .args(["-s", "-m", "notevoice_engine"])
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .env("PYTHONUTF8", "1");
            return command;
        }
    }
    let exe = if cfg!(windows) {
        "notevoice-engine.exe"
    } else {
        "notevoice-engine"
    };
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        let sidecar = dir.join(exe);
        if sidecar.is_file() {
            return Command::new(sidecar);
        }
    }
    if let Some(root) = source_checkout() {
        let python = if cfg!(windows) {
            root.join(".venv/Scripts/python.exe")
        } else {
            root.join(".venv/bin/python")
        };
        let mut command = Command::new(if python.is_file() {
            python
        } else {
            PathBuf::from("python3")
        });
        command.args(["-m", "notevoice_engine"]).current_dir(root);
        return command;
    }
    let mut command = Command::new("python3");
    command.args(["-m", "notevoice_engine"]);
    command
}

impl Engine {
    pub fn start(
        data_dir: &Path,
        ffmpeg_dir: Option<&Path>,
        resources: Option<&Path>,
    ) -> anyhow::Result<Self> {
        let port = free_port(0);
        let token = random_token();
        let logs = data_dir.join("logs");
        std::fs::create_dir_all(&logs)?;
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs.join("engine.log"))?;
        let mut command = command(resources);
        command
            .env("NOTEVOICE_ENGINE_HOST", "127.0.0.1")
            .env("NOTEVOICE_ENGINE_PORT", port.to_string())
            .env("NOTEVOICE_ENGINE_TOKEN", &token)
            .env("NOTEVOICE_DATA_DIR", data_dir)
            .env("NOTEVOICE_MODELS_DIR", data_dir.join("models"))
            // The engine exits when this pipe closes, so a crashed or killed
            // app never leaves an orphaned engine holding models in memory.
            .env("NOTEVOICE_EXIT_WITH_PARENT", "1")
            .stdin(Stdio::piped())
            .stdout(log.try_clone()?)
            .stderr(log);
        if let Some(dir) = ffmpeg_dir {
            command.env("NOTEVOICE_FFMPEG_DIR", dir);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let child = command.spawn()?;
        tracing::info!(port, "engine started (pid {})", child.id());
        Ok(Self {
            child: Mutex::new(Some(child)),
            port,
            token,
        })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Waits until `/health` answers (models load lazily, so this is quick).
    pub async fn wait_ready(&self, timeout: Duration) -> bool {
        let client = reqwest::Client::new();
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(response) = client.get(format!("{}/health", self.url())).send().await {
                if response.status().is_success() {
                    return true;
                }
            }
            if let Ok(mut guard) = self.child.lock() {
                if let Some(child) = guard.as_mut() {
                    if let Ok(Some(status)) = child.try_wait() {
                        tracing::error!(%status, "engine exited during start-up; see logs/engine.log");
                        return false;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        false
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}
