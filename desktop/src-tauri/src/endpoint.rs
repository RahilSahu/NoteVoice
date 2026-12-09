//! Organisation-server ("endpoint") mode.
//!
//! When IT points the app at a company NoteVoice server, the app runs no
//! local engine or gateway: the window opens the server's console, dictation
//! is transcribed by the server, and the user's API key identifies them (on
//! a server with user isolation, they see only their own data).
//!
//! Where the setting comes from, first match wins:
//!   1. `NOTEVOICE_SERVER_URL` / `NOTEVOICE_SERVER_KEY` environment variables
//!   2. Windows policy: `HKLM\SOFTWARE\Policies\NoteVoice` (`ServerUrl`), and
//!      `HKCU\SOFTWARE\Policies\NoteVoice` (`ServerUrl`, `ApiKey`) — GPO/Intune
//!   3. `server.json` in the app's config folder:
//!      `{"url": "https://notevoice.corp.example", "api_key": "nv_…"}`
//!
//! The key is optional: without one the console asks the user to sign in.

use std::path::Path;

use serde::Deserialize;

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub url: String,
    pub api_key: Option<String>,
    pub source: &'static str,
}

#[derive(Deserialize)]
struct ServerFile {
    url: String,
    #[serde(default)]
    api_key: Option<String>,
}

/// Validates and normalises a server URL. Keys must never travel in clear
/// text, so plain `http://` is accepted only for this machine.
pub fn normalise(url: &str) -> anyhow::Result<String> {
    let parsed = tauri::Url::parse(url.trim())
        .map_err(|error| anyhow::anyhow!("server URL '{url}' is not valid: {error}"))?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1");
    match parsed.scheme() {
        "https" => {}
        "http" if local => {}
        other => anyhow::bail!(
            "server URL must use https:// (got {other}://) so API keys are never sent in clear text"
        ),
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        anyhow::bail!("put the API key in api_key, not in the server URL");
    }
    Ok(parsed.origin().ascii_serialization())
}

fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn load(config_dir: &Path) -> anyhow::Result<Option<ServerConfig>> {
    if let Some(url) = clean(std::env::var("NOTEVOICE_SERVER_URL").ok()) {
        return Ok(Some(ServerConfig {
            url: normalise(&url)?,
            api_key: clean(std::env::var("NOTEVOICE_SERVER_KEY").ok()),
            source: "environment",
        }));
    }
    if let Some((url, key)) = windows_policy() {
        return Ok(Some(ServerConfig {
            url: normalise(&url)?,
            api_key: key,
            source: "policy",
        }));
    }
    let file = config_dir.join("server.json");
    if file.is_file() {
        let parsed: ServerFile = serde_json::from_slice(&std::fs::read(&file)?)
            .map_err(|error| anyhow::anyhow!("{}: {error}", file.display()))?;
        return Ok(Some(ServerConfig {
            url: normalise(&parsed.url)?,
            api_key: clean(parsed.api_key),
            source: "server.json",
        }));
    }
    Ok(None)
}

/// Reads the NoteVoice policy keys with `reg.exe` (no extra dependency).
#[cfg(windows)]
fn windows_policy() -> Option<(String, Option<String>)> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let query = |hive: &str, name: &str| -> Option<String> {
        let output = std::process::Command::new("reg")
            .args([
                "query",
                &format!(r"{hive}\SOFTWARE\Policies\NoteVoice"),
                "/v",
                name,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| {
                let mut parts = line.split_whitespace();
                (parts.next()? == name).then_some(())?;
                parts.next()?; // REG_SZ
                Some(parts.collect::<Vec<_>>().join(" "))
            })
            .filter(|value| !value.is_empty())
    };
    let url = query("HKLM", "ServerUrl").or_else(|| query("HKCU", "ServerUrl"))?;
    Some((url, query("HKCU", "ApiKey")))
}

#[cfg(not(windows))]
fn windows_policy() -> Option<(String, Option<String>)> {
    None
}

/// Script run before the server's console loads: hands it the API key so
/// the user is signed in. It only acts on the configured server's origin.
pub fn sign_in_script(config: &ServerConfig) -> Option<String> {
    let key = config.api_key.as_ref()?;
    let origin = serde_json::to_string(&config.url).ok()?;
    let key = serde_json::to_string(key).ok()?;
    Some(format!(
        "(function(){{try{{if(location.origin==={origin}&&!localStorage.getItem('notevoice_token')){{localStorage.setItem('notevoice_token',{key});}}}}catch(e){{}}}})();"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_local_http_is_accepted() {
        assert_eq!(
            normalise("https://notevoice.corp.example/console/").unwrap(),
            "https://notevoice.corp.example"
        );
        assert_eq!(
            normalise("http://127.0.0.1:17493").unwrap(),
            "http://127.0.0.1:17493"
        );
        assert!(normalise("http://notevoice.corp.example").is_err());
        assert!(normalise("https://user:pw@notevoice.corp.example").is_err());
        assert!(normalise("ftp://x").is_err());
    }

    #[test]
    fn server_json_is_read_and_sign_in_is_origin_bound() {
        let dir = std::env::temp_dir().join(format!("nv-endpoint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("server.json"),
            r#"{"url":"https://notevoice.corp.example","api_key":"nv_x\"y"}"#,
        )
        .unwrap();
        if std::env::var("NOTEVOICE_SERVER_URL").is_err() {
            let config = load(&dir).unwrap().unwrap();
            assert_eq!(config.source, "server.json");
            let script = sign_in_script(&config).unwrap();
            assert!(script.contains(r#"location.origin==="https://notevoice.corp.example""#));
            // The key is a JSON string literal: quotes cannot break out.
            assert!(script.contains(r#""nv_x\"y""#));
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
