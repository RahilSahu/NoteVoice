//! Request authentication.
//!
//! Default posture: loopback requests are trusted (single-user desktop use).
//! As soon as the gateway is reachable over a network, `NOTEVOICE_REQUIRE_AUTH`
//! must be on and every request needs a scoped key. Keys are stored hashed.
//!
//! A key may travel in `?token=` / `?key=` only for GET/HEAD, because
//! `EventSource` and `<audio>` cannot set headers. Write requests must carry
//! the key in a header so it never lands in proxy or browser history logs.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;

use axum::extract::{ConnectInfo, State};
use axum::http::{header, Method, Request};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use notevoice_core::security;

use notevoice_core::db::Owned;

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Clone, Debug)]
pub struct Actor(pub String);

/// Who is calling, for per-user data isolation on organisation servers.
///
/// `owner` is the identity rows are stamped with: `key:<key name>` for API
/// keys (name keys after their user — a re-issued key with the same name
/// keeps that user's data) and `local` for keyless loopback use.
#[derive(Clone, Debug)]
pub struct Caller {
    pub owner: String,
    pub admin: bool,
}

impl Caller {
    pub fn local() -> Self {
        Self {
            owner: "local".to_string(),
            admin: true,
        }
    }

    /// Row filter for list queries: `None` = every row (isolation off, or an
    /// admin), `Some(owner)` = only the caller's rows.
    pub fn filter<'a>(&'a self, state: &AppState) -> Option<&'a str> {
        if !state.settings.isolate_users || self.admin {
            None
        } else {
            Some(self.owner.as_str())
        }
    }

    /// Whether a row owned by `owner` is visible to this caller.
    pub fn may_see(&self, state: &AppState, owner: &str) -> bool {
        self.filter(state).is_none_or(|mine| mine == owner)
    }
}

/// Refuses a `voice_id` the caller may not use (another user's cloned voice).
/// Unknown ids pass through so the normal "unknown voice" error still shows.
pub fn ensure_voice_visible(
    state: &AppState,
    caller: &Caller,
    voice_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(id) = voice_id.filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    if caller.filter(state).is_none() {
        return Ok(());
    }
    match state.db.owner_of(Owned::Voice, id)? {
        Some(owner) if !caller.may_see(state, &owner) && !state.db.voice_is_preset(id)? => {
            Err(ApiError::not_found("voice"))
        }
        _ => Ok(()),
    }
}

/// Per-item routes and the kind of row their first path segment names.
/// The second element lists literal sub-paths that are not ids.
const OWNED_ROUTES: &[(&str, Owned, &[&str])] = &[
    ("/api/v1/meetings/", Owned::Meeting, &[]),
    ("/api/v1/captures/", Owned::Capture, &[]),
    ("/api/v1/generations/", Owned::Generation, &[]),
    ("/api/v1/stories/", Owned::Story, &[]),
    ("/api/v1/voices/", Owned::Voice, &["upload", "import"]),
    (
        "/api/v1/calendar/",
        Owned::CalendarEvent,
        &["import", "upcoming"],
    ),
    ("/api/v1/actions/", Owned::Summary, &[]),
    ("/api/v1/dub/projects/", Owned::DubProject, &["from-path"]),
];

/// Refuses access to another user's row with 404 — the same answer as a
/// missing row, so ids cannot be probed for existence (no IDOR oracle).
fn ownership_check(
    state: &AppState,
    caller: &Caller,
    method: &Method,
    path: &str,
) -> Option<Response> {
    let mine = caller.filter(state)?;
    // Organisation-wide counts and host details are for admins once users
    // are isolated from each other.
    if matches!(
        path.trim_end_matches('/'),
        "/api/v1/stats" | "/api/v1/system/info" | "/api/v1/presence"
    ) {
        return Some(ApiError::forbidden("this needs an admin key").into_response());
    }
    for (prefix, kind, literals) in OWNED_ROUTES {
        let Some(rest) = path.strip_prefix(prefix) else {
            continue;
        };
        let id = rest.split('/').next().unwrap_or("");
        if id.is_empty() || literals.contains(&id) {
            return None;
        }
        let owner = match state.db.owner_of(*kind, id) {
            Ok(owner) => owner,
            Err(error) => return Some(ApiError::from(error).into_response()),
        };
        let visible = match (kind, owner) {
            (Owned::Voice, Some(owner)) if owner != mine => {
                // Built-in presets are shared read-only; only admins edit them.
                let preset = state.db.voice_is_preset(id).unwrap_or(false);
                if preset && !matches!(*method, Method::GET | Method::HEAD) {
                    return Some(
                        ApiError::forbidden("only admins can change built-in voices")
                            .into_response(),
                    );
                }
                preset
            }
            (_, Some(owner)) => owner == mine,
            // Dub projects live in the engine; one the gateway never recorded
            // an owner for is not shown to non-admin callers.
            (Owned::DubProject, None) => false,
            // Missing row: let the handler answer its normal 404.
            (_, None) => true,
        };
        if !visible {
            return Some(ApiError::not_found("resource").into_response());
        }
        return None;
    }
    None
}

fn presented_secret(request: &Request<axum::body::Body>) -> Option<String> {
    if let Some(value) = request.headers().get(header::AUTHORIZATION) {
        if let Ok(text) = value.to_str() {
            if let Some(rest) = text
                .strip_prefix("Bearer ")
                .or_else(|| text.strip_prefix("bearer "))
            {
                return Some(rest.trim().to_string());
            }
        }
    }
    if let Some(value) = request.headers().get("x-api-key") {
        if let Ok(text) = value.to_str() {
            return Some(text.trim().to_string());
        }
    }
    None
}

fn secret_from_query(uri: &axum::http::Uri) -> Option<String> {
    let query = uri.query()?;
    let params: HashMap<String, String> = query
        .split('&')
        .filter_map(|pair| {
            let mut parts = pair.splitn(2, '=');
            Some((
                parts.next()?.to_string(),
                parts.next().unwrap_or("").to_string(),
            ))
        })
        .collect();
    params
        .get("token")
        .or_else(|| params.get("key"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The scope a request needs. Operator actions need `admin`; reads `read`;
/// every other mutation `write`. `path` is the full path (`/api/v1/...`).
pub fn required_scope(method: &Method, path: &str) -> &'static str {
    let readable = matches!(*method, Method::GET | Method::HEAD);
    let path = path.trim_end_matches('/');
    let always_admin = path.starts_with("/api/v1/keys") || path == "/api/v1/audit";
    let admin_write = path == "/api/v1/settings"
        || path == "/api/v1/retention"
        || (path.starts_with("/api/v1/hub/") && !path.starts_with("/api/v1/hub/llm"))
        || (path.starts_with("/api/v1/models/") && path.ends_with("/download"))
        || path == "/api/v1/dub/projects/from-path";
    if always_admin || (!readable && admin_write) {
        "admin"
    } else if readable {
        "read"
    } else {
        "write"
    }
}

pub async fn guard(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let forwarded = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok());
    let client =
        security::client_ip(peer.ip(), forwarded, &state.settings.trusted_proxies).to_string();
    if state.auth_throttle.blocked(&client) {
        state.metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
        return ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "too many failed authentication attempts — retry in a minute",
        )
        .retry_after(60)
        .into_response();
    }

    let readable = matches!(*request.method(), Method::GET | Method::HEAD);
    let query_secret = if readable {
        secret_from_query(request.uri())
    } else {
        None
    };

    // Reject rather than ignore: silently trusting a query key on a write would
    // hide the mistake and keep the secret in logs.
    if !readable
        && secret_from_query(request.uri()).is_some()
        && presented_secret(&request).is_none()
    {
        state.metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
        return ApiError::unauthorized(
            "write requests must send the API key in the Authorization header, not the query string",
        )
        .into_response();
    }

    let secret = presented_secret(&request).or(query_secret);
    let full_path = request
        .extensions()
        .get::<axum::extract::OriginalUri>()
        .map(|uri| uri.0.path().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let needed_scope = required_scope(request.method(), &full_path);

    match secret {
        Some(value) => match state.db.find_api_key(&value) {
            Ok(Some(record)) => {
                if !security::has_scope(&record.scopes, needed_scope) {
                    return ApiError::forbidden(format!(
                        "key '{}' lacks the '{needed_scope}' scope",
                        record.name
                    ))
                    .into_response();
                }
                state.auth_throttle.clear(&client);
                let caller = Caller {
                    owner: format!("key:{}", record.name),
                    admin: security::has_scope(&record.scopes, "admin"),
                };
                if let Some(refused) =
                    ownership_check(&state, &caller, request.method(), &full_path)
                {
                    return refused;
                }
                request
                    .extensions_mut()
                    .insert(Actor(format!("key:{}", record.name)));
                request.extensions_mut().insert(caller);
                next.run(request).await
            }
            Ok(None) => {
                state.metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
                state.auth_throttle.record_failure(&client);
                ApiError::unauthorized("invalid API key").into_response()
            }
            Err(error) => ApiError::from(error).into_response(),
        },
        None => {
            if !state.settings.require_auth && security::is_loopback(Some(peer)) {
                if let Err(reason) = browser_may_use_loopback_trust(&request, &state.settings) {
                    state.metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(%reason, path = %full_path, "refused a keyless loopback request");
                    return ApiError::forbidden(reason).into_response();
                }
                request.extensions_mut().insert(Actor("local".to_string()));
                request.extensions_mut().insert(Caller::local());
                next.run(request).await
            } else {
                state.metrics.auth_failures.fetch_add(1, Ordering::Relaxed);
                state.auth_throttle.record_failure(&client);
                ApiError::unauthorized(
                    "missing API key — send Authorization: Bearer <key> (loopback requests are \
                     trusted only while NOTEVOICE_REQUIRE_AUTH=false)",
                )
                .into_response()
            }
        }
    }
}

/// Loopback trust is meant for programs on this machine and the console it
/// serves — not for any web page the user happens to have open. A keyless
/// loopback request is refused when:
///
/// * its `Host` is not this machine (DNS rebinding: a hostile page that
///   re-resolves its own name to 127.0.0.1 still sends its own host name);
/// * a browser says it came from another site (`Origin` that is neither the
///   console's own origin nor configured, or `Sec-Fetch-Site: cross-site`),
///   which stops cross-site form posts (CSRF) to multipart endpoints.
///
/// Requests that carry a valid API key never reach this check.
fn browser_may_use_loopback_trust(
    request: &Request<axum::body::Body>,
    settings: &notevoice_core::config::Settings,
) -> Result<(), String> {
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap_or("\u{fffd}").to_string())
    };
    let host = header("host").or_else(|| request.uri().authority().map(|a| a.to_string()));
    if let Some(host) = &host {
        if !crate::host_allowed(host, &settings.allowed_hosts) {
            return Err(format!(
                "host '{}' is not this machine — loopback requests must use localhost, 127.0.0.1 \
                 or [::1] (add reverse-proxy names to NOTEVOICE_ALLOWED_HOSTS, or send an API key)",
                host.chars().take(80).collect::<String>()
            ));
        }
    }
    if let Some(origin) = header("origin") {
        let same = host
            .as_deref()
            .is_some_and(|host| crate::same_origin(&origin, host));
        if !same && !crate::origin_allowed(&origin, &settings.cors_origins) {
            return Err("cross-site requests need an API key".to_string());
        }
    } else if header("sec-fetch-site").as_deref() == Some("cross-site") {
        return Err("cross-site requests need an API key".to_string());
    }
    Ok(())
}
