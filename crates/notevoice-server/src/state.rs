use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use notevoice_core::config::Settings;
use notevoice_core::db::Db;
use notevoice_core::engine::EngineClient;
use notevoice_core::events::EventBus;
use notevoice_core::models::StorageStats;
use notevoice_core::queue::GenerationQueue;
use notevoice_core::webhooks::Webhooks;

#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub db: Db,
    pub engine: EngineClient,
    pub bus: EventBus,
    pub queue: GenerationQueue,
    /// Webhook fan-out (shared with the generation queue).
    pub webhooks: Webhooks,
    pub started: Instant,
    pub auth_throttle: Arc<AuthThrottle>,
    pub metrics: Arc<Metrics>,
    /// Set when a shutdown signal arrives, so probes stop advertising this
    /// instance as ready while in-flight requests drain.
    pub draining: Arc<AtomicBool>,
}

/// Correlation id for one HTTP request, echoed in `x-request-id`.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// Process-local counters exposed at `/api/v1/metrics` in Prometheus text
/// format. Deliberately allocation-free on the request path: atomics only.
#[derive(Default)]
pub struct Metrics {
    pub requests: AtomicU64,
    pub ok_2xx: AtomicU64,
    pub redirect_3xx: AtomicU64,
    pub client_4xx: AtomicU64,
    pub server_5xx: AtomicU64,
    pub inflight: AtomicU64,
    pub auth_failures: AtomicU64,
    pub timeouts: AtomicU64,
}

impl Metrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&self) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        self.inflight.fetch_add(1, Ordering::Relaxed);
    }

    pub fn finish(&self, status: u16) {
        self.inflight.fetch_sub(1, Ordering::Relaxed);
        let counter = match status {
            500..=599 => &self.server_5xx,
            400..=499 => &self.client_4xx,
            300..=399 => &self.redirect_3xx,
            _ => &self.ok_2xx,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn render(&self, uptime_secs: u64, stats: &StorageStats) -> String {
        let mut out = String::with_capacity(1400);
        let gauge = |out: &mut String, name: &str, help: &str, value: u64| {
            let _ = writeln!(
                out,
                "# HELP {name} {help}\n# TYPE {name} gauge\n{name} {value}"
            );
        };
        let counter = |out: &mut String, name: &str, help: &str, value: u64| {
            let _ = writeln!(
                out,
                "# HELP {name} {help}\n# TYPE {name} counter\n{name} {value}"
            );
        };

        gauge(
            &mut out,
            "notevoice_uptime_seconds",
            "Seconds since the gateway started.",
            uptime_secs,
        );
        counter(
            &mut out,
            "notevoice_requests_total",
            "HTTP requests handled since start.",
            self.requests.load(Ordering::Relaxed),
        );
        let _ = writeln!(
            out,
            "# HELP notevoice_responses_total Responses by status class.\n\
             # TYPE notevoice_responses_total counter"
        );
        for (class, value) in [
            ("2xx", &self.ok_2xx),
            ("3xx", &self.redirect_3xx),
            ("4xx", &self.client_4xx),
            ("5xx", &self.server_5xx),
        ] {
            let _ = writeln!(
                out,
                "notevoice_responses_total{{status=\"{class}\"}} {}",
                value.load(Ordering::Relaxed)
            );
        }
        counter(
            &mut out,
            "notevoice_auth_failures_total",
            "Rejected or missing API keys.",
            self.auth_failures.load(Ordering::Relaxed),
        );
        counter(
            &mut out,
            "notevoice_request_timeouts_total",
            "Requests that exceeded NOTEVOICE_REQUEST_TIMEOUT_SECS.",
            self.timeouts.load(Ordering::Relaxed),
        );
        gauge(
            &mut out,
            "notevoice_inflight_requests",
            "Requests currently being served.",
            self.inflight.load(Ordering::Relaxed),
        );
        gauge(
            &mut out,
            "notevoice_meetings",
            "Stored meetings.",
            stats.meetings as u64,
        );
        gauge(
            &mut out,
            "notevoice_segments",
            "Stored transcript lines.",
            stats.segments as u64,
        );
        gauge(
            &mut out,
            "notevoice_voices",
            "Voice profiles.",
            stats.voices as u64,
        );
        gauge(
            &mut out,
            "notevoice_generations",
            "Stored speech generations.",
            stats.generations as u64,
        );
        gauge(
            &mut out,
            "notevoice_captures",
            "Stored dictation captures.",
            stats.captures as u64,
        );
        gauge(
            &mut out,
            "notevoice_audio_bytes",
            "Bytes of stored audio on disk.",
            stats.audio_bytes,
        );
        out
    }
}

/// Slows down key guessing. Failed attempts are counted per peer address in a
/// rolling window; a blocked peer gets 429 until the window drains. Only
/// failures are recorded, so a busy but correctly authenticated client is
/// never affected.
pub struct AuthThrottle {
    failures: Mutex<HashMap<String, (u32, Instant)>>,
}

const AUTH_WINDOW: Duration = Duration::from_secs(60);
const AUTH_MAX_FAILURES: u32 = 20;

impl Default for AuthThrottle {
    fn default() -> Self {
        Self {
            failures: Mutex::new(HashMap::new()),
        }
    }
}

impl AuthThrottle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn blocked(&self, peer: &str) -> bool {
        let guard = self
            .failures
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match guard.get(peer) {
            Some((count, last)) => *count >= AUTH_MAX_FAILURES && last.elapsed() < AUTH_WINDOW,
            None => false,
        }
    }

    pub fn record_failure(&self, peer: &str) {
        let mut guard = self
            .failures
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = guard.entry(peer.to_string()).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= AUTH_WINDOW {
            *entry = (0, Instant::now());
        }
        entry.0 += 1;
        // Keep the map from growing without bound on a hostile network.
        guard.retain(|_, (_, last)| last.elapsed() < AUTH_WINDOW);
    }

    pub fn clear(&self, peer: &str) {
        let mut guard = self
            .failures
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.remove(peer);
    }
}
