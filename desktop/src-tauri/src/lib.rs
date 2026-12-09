//! NoteVoice desktop shell.
//!
//! * The gateway (Rust) runs **in this process** on a loopback port and
//!   serves the same console the server build serves.
//! * The inference engine (Python) runs as a managed sidecar with a random
//!   token and port, and is stopped when the app quits.
//! * Tray menu: open, new recording, dictate, offline mode, start at login.
//! * Global shortcut `Ctrl/Cmd + Shift + Space`: push-to-talk dictation
//!   into whichever app has focus.
//! * Notifies when a meeting app (Zoom, Teams, …) starts using the mic.
//! * Closing the window hides it to the tray; Quit stops everything.
//! * Organisation mode (`endpoint.rs`): when IT points the app at a company
//!   server, no local engine runs and the server does the work.

mod dictation;
mod endpoint;
mod engine;

use std::sync::Arc;
use std::time::Duration;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_notification::NotificationExt;

use crate::dictation::Dictation;
use crate::engine::Engine;

const DICTATE_LABEL: &str = "Dictate (Ctrl+Shift+Space)";

struct Runtime {
    gateway: String,
    /// API key for an organisation server (None in local mode).
    api_key: Option<String>,
    /// The local engine; None when connected to an organisation server.
    engine: Option<Arc<Engine>>,
    dictation: Dictation,
    shutdown: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn open_view(app: &AppHandle, view: &str) {
    show_main(app);
    // `setView` is the console's own router. Only plain view names are ever
    // spliced into script, so nothing can break out of the string literal.
    if view.is_empty() || !view.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.eval(format!("window.setView && setView('{view}')"));
    }
}

async fn set_offline(gateway: &str, offline: bool) -> anyhow::Result<bool> {
    let response = reqwest::Client::new()
        .post(format!("{gateway}/api/v1/hub/policy"))
        .json(&serde_json::json!({ "offline": offline }))
        .send()
        .await?;
    let body: serde_json::Value = response.json().await?;
    Ok(body
        .get("offline")
        .and_then(|v| v.as_bool())
        .unwrap_or(offline))
}

async fn offline_state(gateway: &str) -> bool {
    match reqwest::Client::new()
        .get(format!("{gateway}/api/v1/hub/policy"))
        .send()
        .await
    {
        Ok(response) => response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v.get("offline").and_then(|o| o.as_bool()))
            .unwrap_or(false),
        Err(_) => false,
    }
}

fn toggle_dictation(app: &AppHandle) {
    let runtime = app.state::<Arc<Runtime>>().inner().clone();
    if runtime.dictation.is_recording() {
        let wav = runtime.dictation.stop();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            match dictation::transcribe(&runtime.gateway, runtime.api_key.as_deref(), wav).await {
                Ok(text) if !text.is_empty() => {
                    let pasted = tokio::task::spawn_blocking({
                        let text = text.clone();
                        move || dictation::paste(&text)
                    })
                    .await;
                    match pasted {
                        Ok(Ok(())) => {}
                        _ => notify(&app, "Dictation copied", "Paste it with Ctrl/Cmd+V."),
                    }
                }
                Ok(_) => notify(&app, "Dictation", "No speech was recognised."),
                Err(error) => notify(&app, "Dictation failed", &error.to_string()),
            }
        });
    } else if let Err(error) = runtime.dictation.start() {
        notify(app, "Microphone unavailable", &error.to_string());
    } else {
        notify(
            app,
            "Listening…",
            "Press Ctrl/Cmd+Shift+Space again to paste the text.",
        );
    }
}

/// Watches for meeting apps that start using the microphone.
fn spawn_presence_watcher(app: AppHandle) {
    std::thread::spawn(move || {
        let mut in_call: std::collections::HashSet<&'static str> = Default::default();
        loop {
            std::thread::sleep(Duration::from_secs(15));
            let apps = notevoice_core::presence::detect();
            let now: std::collections::HashSet<&'static str> = apps
                .iter()
                .filter(|a| a.mic_active == Some(true))
                .map(|a| a.id)
                .collect();
            for app_info in apps
                .iter()
                .filter(|a| now.contains(a.id) && !in_call.contains(a.id))
            {
                notify(
                    &app,
                    &format!("{} call detected", app_info.name),
                    "Open NoteVoice from the tray and choose New recording to capture it locally.",
                );
            }
            in_call = now;
        }
    });
}

fn build_tray(app: &AppHandle, offline: bool, server: Option<&str>) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open NoteVoice", true, None::<&str>)?;
    let record = MenuItem::with_id(app, "record", "New recording", true, None::<&str>)?;
    let dictate = MenuItem::with_id(app, "dictate", DICTATE_LABEL, true, None::<&str>)?;
    let models = MenuItem::with_id(app, "models", "Models…", true, None::<&str>)?;
    // Offline mode is a server-wide policy: only offered for the local engine.
    let offline_item = CheckMenuItem::with_id(
        app,
        "offline",
        "Offline mode",
        server.is_none(),
        offline,
        None::<&str>,
    )?;
    let autostart_on = app.autolaunch().is_enabled().unwrap_or(false);
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        "Start at login",
        true,
        autostart_on,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit NoteVoice", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &record,
            &dictate,
            &PredefinedMenuItem::separator(app)?,
            &models,
            &offline_item,
            &autostart,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let offline_handle = offline_item.clone();
    let autostart_handle = autostart.clone();
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
    TrayIconBuilder::with_id("notevoice")
        .icon(icon)
        .tooltip(match server {
            Some(url) => format!("NoteVoice — {url}"),
            None => "NoteVoice — private by design".to_string(),
        })
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "record" => open_view(app, "record"),
            "models" => open_view(app, "models"),
            "dictate" => toggle_dictation(app),
            "offline" => {
                let wanted = offline_handle.is_checked().unwrap_or(false);
                let runtime = app.state::<Arc<Runtime>>().inner().clone();
                let item = offline_handle.clone();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    match set_offline(&runtime.gateway, wanted).await {
                        Ok(state) => {
                            let _ = item.set_checked(state);
                            notify(
                                &app,
                                if state {
                                    "Offline mode on"
                                } else {
                                    "Offline mode off"
                                },
                                if state {
                                    "No downloads and no cloud providers."
                                } else {
                                    "Model downloads are allowed again."
                                },
                            );
                        }
                        Err(error) => {
                            let _ = item.set_checked(!wanted);
                            notify(&app, "Could not change offline mode", &error.to_string());
                        }
                    }
                });
            }
            "autostart" => {
                let launcher = app.autolaunch();
                let enable = autostart_handle.is_checked().unwrap_or(false);
                let result = if enable {
                    launcher.enable()
                } else {
                    launcher.disable()
                };
                if result.is_err() {
                    let _ = autostart_handle.set_checked(!enable);
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn data_dir(app: &AppHandle) -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("NOTEVOICE_DATA_DIR") {
        if !dir.trim().is_empty() {
            return dir.into();
        }
    }
    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("notevoice"))
}

fn ui_dir(app: &AppHandle) -> std::path::PathBuf {
    if let Ok(resources) = app.path().resource_dir() {
        let bundled = resources.join("ui");
        if bundled.join("index.html").is_file() {
            return bundled;
        }
    }
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ui")
}

fn ffmpeg_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    let dir = app.path().resource_dir().ok()?.join("ffmpeg");
    dir.is_dir().then_some(dir)
}

/// Organisation mode: no local engine or gateway; the window, dictation and
/// tray all talk to the company server with the user's key.
fn connect_to_server(
    app: &mut tauri::App,
    handle: &AppHandle,
    server: endpoint::ServerConfig,
    shortcut: Shortcut,
) -> Result<(), Box<dyn std::error::Error>> {
    tracing::info!(url = %server.url, source = server.source, "organisation server mode");
    app.manage(Arc::new(Runtime {
        gateway: server.url.clone(),
        api_key: server.api_key.clone(),
        engine: None,
        dictation: Dictation::default(),
        shutdown: std::sync::Mutex::new(None),
    }));
    let mut builder =
        WebviewWindowBuilder::new(app, "main", WebviewUrl::External(server.url.parse()?))
            .title("NoteVoice")
            .inner_size(1280.0, 840.0)
            .min_inner_size(880.0, 600.0)
            .visible(!std::env::args().any(|a| a == "--hidden"));
    if let Some(script) = endpoint::sign_in_script(&server) {
        builder = builder.initialization_script(&script);
    }
    let window = builder.build()?;
    let window_handle = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = window_handle.hide();
        }
    });
    let host = server
        .url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .to_string();
    build_tray(handle, false, Some(&host))?;
    if handle.global_shortcut().register(shortcut).is_err() {
        tracing::warn!(
            "Ctrl+Shift+Space is taken by another app; dictation stays available from the tray"
        );
    }
    spawn_presence_watcher(handle.clone());
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .try_init();

    let shortcut = Shortcut::new(Some(Modifiers::SHIFT | Modifiers::CONTROL), Code::Space);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, pressed, event| {
                    if pressed == &shortcut && event.state() == ShortcutState::Pressed {
                        toggle_dictation(app);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            let handle = app.handle().clone();
            let config_dir = handle
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("notevoice"));
            if let Some(server) = endpoint::load(&config_dir)? {
                return connect_to_server(app, &handle, server, shortcut);
            }
            let data = data_dir(&handle);
            std::fs::create_dir_all(&data)?;

            let resources = handle.path().resource_dir().ok();
            // Bundled ffmpeg (Windows build) for MP3/M4B/Opus exports from
            // the in-process gateway; the engine gets it via NOTEVOICE_FFMPEG_DIR.
            if let Some(dir) = ffmpeg_dir(&handle) {
                let exe = dir.join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
                if exe.is_file() && std::env::var_os("NOTEVOICE_FFMPEG").is_none() {
                    std::env::set_var("NOTEVOICE_FFMPEG", exe);
                }
            }
            let engine = Arc::new(Engine::start(
                &data,
                ffmpeg_dir(&handle).as_deref(),
                resources.as_deref(),
            )?);
            let port = engine::free_port(17493);
            let gateway = format!("http://127.0.0.1:{port}");

            let mut settings = notevoice_core::config::Settings::from_env();
            settings.bind = format!("127.0.0.1:{port}");
            settings.data_dir = data.clone();
            settings.engine_url = engine.url();
            settings.engine_token = engine.token.clone();
            settings.ui_dir = ui_dir(&handle);
            settings.require_auth = false;

            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
            let listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
            listener.set_nonblocking(true)?;
            tauri::async_runtime::spawn(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(error) => return tracing::error!("gateway listener: {error}"),
                };
                let stop = async move {
                    let _ = stop_rx.await;
                };
                if let Err(error) = notevoice_server::serve_on(settings, listener, stop).await {
                    tracing::error!("gateway stopped: {error:#}");
                }
            });

            let runtime = Arc::new(Runtime {
                gateway: gateway.clone(),
                api_key: None,
                engine: Some(engine.clone()),
                dictation: Dictation::default(),
                shutdown: std::sync::Mutex::new(Some(stop_tx)),
            });
            app.manage(runtime);

            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(gateway.parse()?))
                .title("NoteVoice")
                .inner_size(1280.0, 840.0)
                .min_inner_size(880.0, 600.0)
                .visible(!std::env::args().any(|a| a == "--hidden"))
                .build()?;
            let window_handle = window.clone();
            window.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window_handle.hide();
                }
            });

            let offline = tauri::async_runtime::block_on(async {
                engine.wait_ready(Duration::from_secs(45)).await;
                offline_state(&gateway).await
            });
            build_tray(&handle, offline, None)?;
            if handle.global_shortcut().register(shortcut).is_err() {
                tracing::warn!("Ctrl+Shift+Space is taken by another app; dictation stays available from the tray");
            }
            spawn_presence_watcher(handle);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building NoteVoice");

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            if let Some(runtime) = app.try_state::<Arc<Runtime>>() {
                if let Some(stop) = runtime.shutdown.lock().ok().and_then(|mut s| s.take()) {
                    let _ = stop.send(());
                }
                if let Some(engine) = &runtime.engine {
                    engine.stop();
                }
            }
        }
    });
}
