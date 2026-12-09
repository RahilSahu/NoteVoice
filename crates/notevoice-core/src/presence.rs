//! Meeting-app detection: is Zoom/Teams/Webex/… running, and is it using
//! the microphone right now?
//!
//! Only the names of *known meeting apps* are reported, never the full
//! process list. Microphone use comes from the OS where it is exposed
//! without extra permissions: PulseAudio/PipeWire source outputs on Linux and
//! the CapabilityAccessManager consent store on Windows. On macOS only the
//! running state is reported.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DetectedApp {
    pub id: &'static str,
    pub name: &'static str,
    /// `Some(true)` when the OS reports the app is capturing the microphone.
    pub mic_active: Option<bool>,
}

/// (id, display name, process-name needles in lowercase)
const APPS: &[(&str, &str, &[&str])] = &[
    (
        "zoom",
        "Zoom",
        &[
            "zoom.us",
            "zoom",
            "zoom.exe",
            "cpthost",
            "cpthost.exe",
            "zoomwebviewhost",
        ],
    ),
    (
        "teams",
        "Microsoft Teams",
        &[
            "teams",
            "teams.exe",
            "ms-teams",
            "ms-teams.exe",
            "msteams",
            "teams2",
        ],
    ),
    (
        "webex",
        "Webex",
        &[
            "webex",
            "webexhost",
            "ciscowebexstart",
            "ciscocollabhost",
            "atmgr.exe",
            "webex.exe",
        ],
    ),
    ("slack", "Slack (huddle)", &["slack", "slack.exe"]),
    ("discord", "Discord", &["discord", "discord.exe"]),
    ("skype", "Skype", &["skype", "skype.exe", "skypeforlinux"]),
    (
        "gotomeeting",
        "GoTo Meeting",
        &["g2mcomm", "g2mstart", "gotomeeting", "goto"],
    ),
    ("chime", "Amazon Chime", &["amazon chime", "chime.exe"]),
    ("bluejeans", "BlueJeans", &["bluejeans", "bluejeans.exe"]),
    ("facetime", "FaceTime", &["facetime"]),
    ("whatsapp", "WhatsApp", &["whatsapp", "whatsapp.exe"]),
    ("signal", "Signal", &["signal", "signal.exe"]),
];

fn matches(process: &str, needles: &[&str]) -> bool {
    let name = process.trim().to_ascii_lowercase();
    let stem = name.trim_end_matches(".exe");
    needles
        .iter()
        .any(|needle| name == *needle || stem == needle.trim_end_matches(".exe"))
}

/// Maps a list of process names (and names capturing the mic) to known apps.
pub fn classify(processes: &[String], mic_users: &[String]) -> Vec<DetectedApp> {
    let mut found = Vec::new();
    for (id, name, needles) in APPS {
        if processes.iter().any(|p| matches(p, needles)) {
            let mic = if mic_users.is_empty() {
                None
            } else {
                Some(mic_users.iter().any(|p| {
                    let lower = p.to_ascii_lowercase();
                    matches(p, needles)
                        || needles
                            .iter()
                            .any(|n| lower.contains(n.trim_end_matches(".exe")))
                }))
            };
            found.push(DetectedApp {
                id,
                name,
                mic_active: mic,
            });
        }
    }
    found
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(target_os = "linux")]
fn processes() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(pid) = file_name.to_str() else {
                continue;
            };
            if !pid.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
                names.push(comm.trim().to_string());
            }
        }
    }
    names
}

#[cfg(target_os = "macos")]
fn processes() -> Vec<String> {
    run("ps", &["-axco", "command"])
        .map(|out| out.lines().skip(1).map(|l| l.trim().to_string()).collect())
        .unwrap_or_default()
}

#[cfg(target_os = "windows")]
fn processes() -> Vec<String> {
    run("tasklist", &["/fo", "csv", "/nh"])
        .map(|out| {
            out.lines()
                .filter_map(|line| line.split(',').next())
                .map(|name| name.trim_matches('"').to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn processes() -> Vec<String> {
    Vec::new()
}

/// Applications currently recording from a microphone, where the OS says so.
fn mic_users() -> Vec<String> {
    if cfg!(target_os = "linux") {
        // `application.process.binary = "zoom"` lines of active capture streams.
        if let Some(out) = run("pactl", &["list", "source-outputs"]) {
            return out
                .lines()
                .filter_map(|line| {
                    let line = line.trim();
                    line.strip_prefix("application.process.binary = ")
                        .or_else(|| line.strip_prefix("application.name = "))
                        .map(|value| value.trim_matches('"').to_string())
                })
                .collect();
        }
    }
    if cfg!(target_os = "windows") {
        // Apps with LastUsedTimeStop == 0 are capturing the mic right now.
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
        if let Some(out) = run("reg", &["query", key, "/s"]) {
            let mut users = Vec::new();
            let mut current = String::new();
            for line in out.lines() {
                if line.starts_with("HKEY_") {
                    current = line.rsplit('\\').next().unwrap_or("").replace('#', "\\");
                } else if line.contains("LastUsedTimeStop") && line.trim_end().ends_with("0x0") {
                    users.push(current.rsplit('\\').next().unwrap_or("").to_string());
                }
            }
            return users;
        }
    }
    Vec::new()
}

pub fn detect() -> Vec<DetectedApp> {
    classify(&processes(), &mic_users())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn known_apps_are_recognised_by_process_name() {
        let found = classify(&names(&["bash", "zoom.us", "Teams.exe", "firefox"]), &[]);
        let ids: Vec<_> = found.iter().map(|app| app.id).collect();
        assert_eq!(ids, vec!["zoom", "teams"]);
        assert!(found.iter().all(|app| app.mic_active.is_none()));
    }

    #[test]
    fn microphone_use_marks_the_app_in_a_call() {
        let found = classify(&names(&["zoom", "slack"]), &names(&["zoom"]));
        assert_eq!(found[0].mic_active, Some(true));
        assert_eq!(found[1].mic_active, Some(false));
    }

    #[test]
    fn unrelated_processes_are_never_reported() {
        assert!(classify(&names(&["zoomer", "teamspeak3", "sshd"]), &[]).is_empty());
    }
}
