//! NoteVoice.ai gateway: state bootstrap plus the HTTP surface.
//!
//! Kept as a library so tests can drive the real router without binding a port.

pub mod auth;
pub mod error;
pub mod llm_settings;
pub mod routes;
pub mod state;

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use tracing::Instrument;

use notevoice_core::config::Settings;
use notevoice_core::db::Db;
use notevoice_core::engine::EngineClient;
use notevoice_core::events::EventBus;
use notevoice_core::queue::GenerationQueue;

use crate::state::{AppState, AuthThrottle, Metrics, RequestId};

/// Content policy for the bundled console. The UI ships no inline scripts and
/// no third-party origins, so everything can be locked to `self`.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; \
     style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
     media-src 'self' blob:; connect-src 'self'; font-src 'self' data:; \
     object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Whether a browser `Origin` may call the API.
///
/// Configured origins match exactly. With no configuration, only loopback
/// origins are allowed — and the host is compared as a whole, because a
/// substring check would accept `https://localhost.attacker.example`.
pub fn origin_allowed(origin: &str, allowed: &[String]) -> bool {
    if allowed.iter().any(|candidate| candidate == origin) {
        return true;
    }
    if !allowed.is_empty() {
        return false;
    }
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    )
}

/// Whether a `Host` header names this machine.
///
/// Loopback requests are trusted without a key, so the host name is what
/// stops DNS rebinding: a page on `attacker.example` that re-resolves its own
/// name to 127.0.0.1 still sends `Host: attacker.example`.
pub fn host_allowed(host: &str, allowed: &[String]) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if allowed.contains(&host) {
        return true;
    }
    let name = if let Some(rest) = host.strip_prefix('[') {
        let Some((inner, tail)) = rest.split_once(']') else {
            return false;
        };
        let port_ok = tail.is_empty()
            || tail
                .strip_prefix(':')
                .is_some_and(|port| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
        if !port_ok {
            return false;
        }
        inner.to_string()
    } else {
        match host.rsplit_once(':') {
            Some((name, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
                name.to_string()
            }
            Some(_) => return false,
            None => host.clone(),
        }
    };
    matches!(name.as_str(), "localhost" | "127.0.0.1" | "::1") || allowed.contains(&name)
}

/// Whether `origin` is the same origin as the (already validated) `host`.
pub fn same_origin(origin: &str, host: &str) -> bool {
    origin
        .split_once("://")
        .map(|(scheme, authority)| {
            matches!(scheme, "http" | "https") && authority.eq_ignore_ascii_case(host.trim())
        })
        .unwrap_or(false)
}

async fn security_headers(request: Request<axum::body::Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), geolocation=(), microphone=(self)"),
    );
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

/// A client-supplied correlation id is reused only when it is short and
/// harmless; anything else is replaced so a hostile header cannot inject log
/// lines or blow up response sizes.
fn request_id(request: &Request<axum::body::Body>) -> String {
    if let Some(value) = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
    {
        let trimmed = value.trim();
        let acceptable = !trimmed.is_empty()
            && trimmed.len() <= 64
            && trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if acceptable {
            return trimmed.to_string();
        }
    }
    uuid::Uuid::new_v4().simple().to_string()[..16].to_string()
}

/// Outermost application middleware: correlation id, request budget and
/// metrics. SSE is exempt from the budget because a progress stream is
/// supposed to stay open.
async fn observe(
    axum::extract::State(state): axum::extract::State<AppState>,
    mut request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let id = request_id(&request);
    request.extensions_mut().insert(RequestId(id.clone()));
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let events = path.ends_with("/events");
    let budget = state.settings.request_timeout_secs;

    state.metrics.begin();
    let span = tracing::info_span!("request", id = %id, %method, %path);
    let started = std::time::Instant::now();

    let mut response = if budget > 0 && !events {
        match tokio::time::timeout(
            Duration::from_secs(budget),
            next.run(request).instrument(span),
        )
        .await
        {
            Ok(response) => response,
            Err(_) => {
                state.metrics.timeouts.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(id = %id, %method, %path, budget, "request exceeded its time budget");
                (
                    StatusCode::GATEWAY_TIMEOUT,
                    Json(json!({
                        "error": "request timed out",
                        "budget_seconds": budget,
                        "hint": "raise NOTEVOICE_REQUEST_TIMEOUT_SECS for long local model runs",
                    })),
                )
                    .into_response()
            }
        }
    } else {
        next.run(request).instrument(span).await
    };

    state.metrics.finish(response.status().as_u16());
    let elapsed_ms = started.elapsed().as_millis().to_string();
    if let Ok(value) = HeaderValue::from_str(&id) {
        response.headers_mut().insert("x-request-id", value);
    }
    if let Ok(value) = HeaderValue::from_str(&elapsed_ms) {
        response.headers_mut().insert("x-response-time-ms", value);
    }
    response
}

async fn api_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "error": "unknown API endpoint",
            "hint": "the gateway API lives under /api/v1; see docs/API.md",
        })),
    )
        .into_response()
}

/// Opens the database, applies bootstrap configuration and starts the
/// generation queue. Safe to call from a test: it only touches `settings.data_dir`.
pub fn init_state(settings: Settings) -> anyhow::Result<AppState> {
    settings.ensure_dirs().context("preparing data directory")?;

    let db = Db::open(&settings.db_path())?;
    let presets = db.seed_presets()?;
    if presets > 0 {
        tracing::info!(count = presets, "seeded preset voices");
    }
    let recovered = db.recover_running_generations()?;
    if recovered > 0 {
        tracing::warn!(
            count = recovered,
            "marked interrupted generations as failed"
        );
    }

    // Persist bootstrap keys as hashes only.
    for (name, secret, scopes) in settings.bootstrap_keys() {
        db.ensure_api_key(&name, &secret, &scopes)?;
    }
    if settings.require_auth && db.api_key_count()? == 0 {
        let (record, secret) = db.add_api_key("generated", &["*".to_string()])?;
        // Printed once on first start so an operator can capture it. No key
        // material is ever written to a file or the audit log.
        eprintln!("\n=== NoteVoice API key created ===");
        eprintln!("name: {}\nkey:  {secret}\n", record.name);
        eprintln!("Store it in your secret manager; it will not be shown again.\n");
    }

    let engine = EngineClient::new(&settings.engine_url, &settings.engine_token);
    let bus = EventBus::new();
    let webhooks = notevoice_core::webhooks::Webhooks::from_settings(&settings, Some(db.clone()));
    if webhooks.is_enabled() {
        tracing::info!(count = webhooks.urls().len(), "webhook fan-out enabled");
    }
    let queue = GenerationQueue::start_with_webhooks(
        db.clone(),
        engine.clone(),
        settings.audio_dir(),
        settings.default_tts_engine.clone(),
        bus.clone(),
        webhooks.clone(),
    );

    let state = AppState {
        settings: Arc::new(settings),
        db,
        engine,
        bus,
        queue,
        webhooks,
        started: std::time::Instant::now(),
        auth_throttle: Arc::new(AuthThrottle::new()),
        metrics: Arc::new(Metrics::new()),
        draining: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };

    spawn_retention(state.db.clone(), state.settings.clone());
    Ok(state)
}

/// Builds the full router: static console, health probe, MCP, versioned API.
pub fn build_app(state: AppState) -> Router {
    let settings = state.settings.clone();

    let api = Router::new()
        .merge(routes::meetings::router())
        .merge(routes::voices::router())
        .merge(routes::audio::router())
        .merge(routes::stories::router())
        .merge(routes::models::router())
        .merge(routes::hub::router())
        .merge(routes::dub::router())
        .merge(routes::workspace::router())
        .merge(routes::insights::router())
        .merge(routes::stream::router())
        .merge(routes::system::router())
        // One ceiling for every upload, so a client cannot stream an unbounded
        // body into memory before a handler gets to check it.
        .layer(axum::extract::DefaultBodyLimit::max(
            settings
                .max_upload_mb
                .saturating_mul(1024 * 1024)
                .saturating_add(1024 * 1024),
        ))
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard));

    // Anything under /api that is not a real endpoint answers JSON, never the
    // console HTML: API clients should see 404, not a 200 page.
    let api_root = Router::new().nest("/v1", api).fallback(api_not_found);

    // OpenAI-compatible surface at /v1 (not /api/v1), behind the *same* auth
    // guard and body limit as the native API: no unauthenticated hole when
    // NOTEVOICE_REQUIRE_AUTH=true.
    let openai = Router::new()
        .merge(routes::openai::router())
        .layer(axum::extract::DefaultBodyLimit::max(
            settings
                .max_upload_mb
                .saturating_mul(1024 * 1024)
                .saturating_add(1024 * 1024),
        ))
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard))
        .fallback(api_not_found);

    // MCP is a write surface (speak/summarise): it must sit behind the same
    // auth middleware as the REST API.
    let mcp = Router::new()
        .route("/mcp", post(routes::mcp::handle))
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard));

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate({
            let allowed = settings.cors_origins.clone();
            move |origin, _| {
                origin
                    .to_str()
                    .map(|value| origin_allowed(value, &allowed))
                    .unwrap_or(false)
            }
        }))
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any);

    let ui = ServeDir::new(&settings.ui_dir)
        .append_index_html_on_directories(true)
        .fallback(ServeFile::new(settings.ui_dir.join("index.html")));

    Router::new()
        .route("/healthz", get(routes::system::healthz))
        .route("/readyz", get(routes::system::healthz))
        .merge(mcp)
        .nest("/api", api_root)
        .nest("/v1", openai)
        .fallback_service(ui)
        .layer(middleware::from_fn_with_state(state.clone(), observe))
        .layer(cors)
        .layer(middleware::from_fn(security_headers))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Deletes recordings and transcripts older than `NOTEVOICE_RETENTION_DAYS`.
/// Runs once at startup and then every six hours. A value of 0 (the default)
/// keeps everything forever, which is the right default for a private archive.
pub fn spawn_retention(db: Db, settings: Arc<Settings>) {
    if settings.retention_days == 0 {
        return;
    }
    tokio::spawn(async move {
        loop {
            match prune_once(&db, &settings) {
                Ok(0) => {}
                Ok(removed) => tracing::info!(
                    removed,
                    days = settings.retention_days,
                    "retention pruned old records"
                ),
                Err(error) => tracing::warn!(error = %error, "retention pass failed"),
            }
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        }
    });
}

fn prune_once(db: &Db, settings: &Settings) -> anyhow::Result<usize> {
    let days = settings.retention_days;
    let cutoff = (chrono::Utc::now() - chrono::Duration::days(days as i64))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let removed = db.prune_older_than(&cutoff)?;

    let deadline = std::time::SystemTime::now()
        .checked_sub(Duration::from_secs(days.saturating_mul(86_400)))
        .unwrap_or(std::time::UNIX_EPOCH);
    for dir in [settings.recordings_dir(), settings.audio_dir()] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_file() && meta.modified().map(|at| at < deadline).unwrap_or(false) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(removed)
}

/// Waits for SIGINT/SIGTERM so in-flight requests finish before exit.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(error = %error, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received, draining connections");
}

/// Binds `settings.bind` and serves until a shutdown signal arrives.
pub async fn serve(settings: Settings) -> anyhow::Result<()> {
    let addr: SocketAddr = settings.bind.parse().context("invalid NOTEVOICE_BIND")?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    serve_on(settings, listener, shutdown_signal()).await
}

/// Serves on an already-bound listener until `stop` resolves. Used by the
/// desktop app, which embeds the gateway in-process on a loopback port.
pub async fn serve_on(
    settings: Settings,
    listener: tokio::net::TcpListener,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let state = init_state(settings)?;
    let app = build_app(state.clone());
    let settings = state.settings.clone();
    let addr = listener.local_addr()?;

    tracing::info!(%addr, data_dir = %settings.data_dir.display(), "NoteVoice gateway listening");
    if addr.ip().is_loopback() {
        tracing::info!("loopback-only mode: data never leaves this host");
    } else if !settings.require_auth {
        tracing::warn!(
            "listening on a non-loopback address without NOTEVOICE_REQUIRE_AUTH — \
             set NOTEVOICE_REQUIRE_AUTH=true before exposing this port"
        );
    }

    // Flip the drain flag the instant a signal arrives: load balancers and
    // Kubernetes stop sending new work while in-flight requests finish.
    let draining = state.draining.clone();
    let shutdown = async move {
        stop.await;
        draining.store(true, Ordering::SeqCst);
    };

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{host_allowed, origin_allowed, same_origin};

    #[test]
    fn hosts_that_name_this_machine() {
        for host in [
            "localhost",
            "localhost:17493",
            "127.0.0.1:17493",
            "[::1]:17493",
            "[::1]",
            "LOCALHOST",
        ] {
            assert!(host_allowed(host, &[]), "{host}");
        }
        for host in [
            "attacker.example",
            "attacker.example:17493",
            "localhost.attacker.example",
            "127.0.0.1.nip.io:17493",
            "127.0.0.1:17493x",
            "[::1]x",
            "",
        ] {
            assert!(!host_allowed(host, &[]), "{host}");
        }
        let allowed = vec!["notes.internal".to_string()];
        assert!(host_allowed("notes.internal:8443", &allowed));
        assert!(!host_allowed("notes.internal.evil", &allowed));
        assert!(same_origin("http://127.0.0.1:17493", "127.0.0.1:17493"));
        assert!(!same_origin("http://127.0.0.1:17494", "127.0.0.1:17493"));
        assert!(!same_origin("null", "127.0.0.1:17493"));
    }

    #[test]
    fn loopback_origins_are_allowed_by_default() {
        for origin in [
            "http://localhost:3000",
            "https://127.0.0.1:17493",
            "http://[::1]:5173",
        ] {
            assert!(origin_allowed(origin, &[]), "{origin}");
        }
    }

    #[test]
    fn lookalike_hosts_are_rejected() {
        for origin in [
            "https://localhost.attacker.example",
            "https://127.0.0.1.evil.example",
            "http://localhost@evil.example",
            "null",
            "file://localhost",
        ] {
            assert!(!origin_allowed(origin, &[]), "{origin}");
        }
    }

    #[test]
    fn configured_origins_match_exactly() {
        let allowed = vec!["https://notes.example.com".to_string()];
        assert!(origin_allowed("https://notes.example.com", &allowed));
        assert!(!origin_allowed("https://notes.example.com.evil", &allowed));
        assert!(!origin_allowed("http://localhost:3000", &allowed));
    }
}
