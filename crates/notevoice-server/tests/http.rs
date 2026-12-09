//! HTTP-level integration tests against the real router.
//!
//! These run without binding a port: `tower::ServiceExt::oneshot` drives the
//! same middleware stack the binary serves, including auth, CORS, body limits
//! and security headers.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use tower::ServiceExt;

use notevoice_core::config::Settings;
use notevoice_server::{build_app, init_state};

const LOOPBACK: ([u8; 4], u16) = ([127, 0, 0, 1], 50000);

fn settings(name: &str) -> Settings {
    let mut settings = Settings::from_env();
    settings.data_dir =
        std::env::temp_dir().join(format!("notevoice-http-{name}-{}", uuid::Uuid::new_v4()));
    settings.ui_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    settings.require_auth = false;
    settings.retention_days = 0;
    settings.cors_origins = Vec::new();
    settings.api_key = String::new();
    settings.api_keys = String::new();
    settings
}

fn app(name: &str) -> Router {
    let state = init_state(settings(name)).expect("state");
    build_app(state)
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

async fn send(app: &Router, mut request: Request<Body>) -> Reply {
    request
        .extensions_mut()
        .insert(ConnectInfo::<SocketAddr>(SocketAddr::from(LOOPBACK)));
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    Reply {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).to_string(),
    }
}

async fn get(app: &Router, uri: &str) -> Reply {
    send(
        app,
        Request::builder().uri(uri).body(Body::empty()).unwrap(),
    )
    .await
}

async fn get_with(app: &Router, uri: &str, header: (&str, &str)) -> Reply {
    send(
        app,
        Request::builder()
            .uri(uri)
            .header(header.0, header.1)
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

async fn post_json(app: &Router, uri: &str, body: &str) -> Reply {
    send(
        app,
        Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn unknown_api_paths_answer_json_404() {
    let app = app("notfound");
    for uri in ["/api/v1/nope", "/api/v2/nope", "/api/nope"] {
        let reply = get(&app, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
        assert!(
            reply.body.contains("unknown API endpoint"),
            "{uri} returned {}",
            reply.body
        );
        assert_eq!(
            reply
                .headers
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("application/json"),
            "{uri}"
        );
    }
}

#[tokio::test]
async fn console_is_served_with_security_headers() {
    let app = app("headers");
    let reply = get(&app, "/").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("<title>NoteVoice"), "console body");
    assert_eq!(
        reply
            .headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        reply
            .headers
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    let csp = reply
        .headers
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .expect("csp header");
    assert!(csp.contains("script-src 'self'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
}

#[tokio::test]
async fn health_probe_reports_database_and_no_paths() {
    let app = app("health");
    let reply = get(&app, "/healthz").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.body.contains("\"database\":{\"ok\":true}"),
        "{}",
        reply.body
    );
    assert_ne!(
        reply
            .headers
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        None
    );
    assert!(
        !reply.body.contains("data_dir"),
        "unauthenticated probe must not expose paths: {}",
        reply.body
    );
}

#[tokio::test]
async fn cors_accepts_loopback_and_rejects_lookalikes() {
    let app = app("cors");

    let allowed = get_with(&app, "/api/v1/stats", ("origin", "http://localhost:3000")).await;
    assert_eq!(
        allowed
            .headers
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://localhost:3000")
    );

    for origin in [
        "https://localhost.attacker.example",
        "https://127.0.0.1.evil.example",
    ] {
        let rejected = get_with(&app, "/api/v1/stats", ("origin", origin)).await;
        assert!(
            rejected
                .headers
                .get("access-control-allow-origin")
                .is_none(),
            "{origin} was allowed"
        );
    }
}

#[tokio::test]
async fn auth_scopes_and_header_only_writes() {
    let settings = {
        let mut settings = settings("auth");
        settings.require_auth = true;
        settings
    };
    let state = init_state(settings).expect("state");
    let (record, secret) = state
        .db
        .add_api_key("reader", &["read".to_string()])
        .expect("key");
    let app = build_app(state);

    let anonymous = get(&app, "/api/v1/stats").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let invalid = get_with(&app, "/api/v1/stats", ("authorization", "Bearer nv_wrong")).await;
    assert_eq!(invalid.status, StatusCode::UNAUTHORIZED);

    let bearer = format!("Bearer {secret}");
    let read = get_with(&app, "/api/v1/stats", ("authorization", &bearer)).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);

    // A read key may read but never write.
    let write = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/meetings")
            .header("authorization", &bearer)
            .header("content-type", "application/json")
            .body(Body::from("{\"title\":\"nope\"}"))
            .unwrap(),
    )
    .await;
    assert_eq!(write.status, StatusCode::FORBIDDEN);

    // Query-string credentials are Sreaming-only: writes must use a header.
    let query_write = post_json(&app, &format!("/api/v1/meetings?token={secret}"), "{}").await;
    assert_eq!(query_write.status, StatusCode::UNAUTHORIZED);

    // ... and reads may use the query string (EventSource cannot set headers).
    let query_read = get(&app, &format!("/api/v1/stats?token={secret}")).await;
    assert_eq!(query_read.status, StatusCode::OK, "{}", query_read.body);

    // A read-scoped key also cannot reach admin-only writes.
    let admin = send(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/keys/{}", record.id))
            .header("authorization", &bearer)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(admin.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_last_api_key_cannot_be_deleted() {
    // Bootstrap without auth so no key is generated for us, then add exactly one.
    let mut state = init_state(settings("lastkey")).expect("state");
    let (record, secret) = state
        .db
        .add_api_key("admin", &["*".to_string()])
        .expect("key");
    assert_eq!(state.db.api_key_count().unwrap(), 1);
    let mut required = (*state.settings).clone();
    required.require_auth = true;
    state.settings = Arc::new(required);
    let app = build_app(state);

    let response = send(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/keys/{}", record.id))
            .header("authorization", format!("Bearer {secret}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(response.status, StatusCode::CONFLICT, "{}", response.body);
}

#[tokio::test]
async fn oversized_uploads_are_refused_before_parsing() {
    let settings = {
        let mut settings = settings("bodylimit");
        settings.max_upload_mb = 1;
        settings
    };
    let app = build_app(init_state(settings).expect("state"));

    let body = "x".repeat(3 * 1024 * 1024);
    let reply = post_json(&app, "/api/v1/meetings", &body).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn settings_and_exports_reject_invalid_input() {
    let app = app("validation");

    let huge = "v".repeat(9000);
    let reply = send(
        &app,
        Request::builder()
            .method("PATCH")
            .uri("/api/v1/settings")
            .header("content-type", "application/json")
            .body(Body::from(format!("{{\"values\":{{\"k\":\"{huge}\"}}}}")))
            .unwrap(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert!(reply.body.contains("8 KB"), "{}", reply.body);

    let created = post_json(&app, "/api/v1/meetings", "{\"title\":\"Validation\"}").await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let id = created
        .body
        .split("\"id\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("meeting id")
        .to_string();

    let bad_export = get(&app, &format!("/api/v1/meetings/{id}/export?format=exe")).await;
    assert_eq!(bad_export.status, StatusCode::BAD_REQUEST);

    let missing = get(&app, "/api/v1/meetings/does-not-exist").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert!(missing.body.contains("meeting not found"));
}

#[tokio::test]
async fn openai_models_list_shape() {
    let app = app("openai-models");
    let reply = get(&app, "/v1/models").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let value: serde_json::Value = serde_json::from_str(&reply.body).expect("json body");
    assert_eq!(value["object"], "list");
    let data = value["data"].as_array().expect("data array");
    assert!(
        !data.is_empty(),
        "fallback must list at least the default engine"
    );
    for entry in data {
        assert_eq!(entry["object"], "model");
        assert!(entry["id"].is_string(), "{entry}");
    }
    // No engine is running in tests, so the fallback is the default engine.
    assert_eq!(data[0]["id"], "kokoro");
}

#[tokio::test]
async fn openai_speech_validation_errors() {
    let app = app("openai-speech");

    // Missing input.
    let missing = post_json(
        &app,
        "/v1/audio/speech",
        "{\"model\":\"tts-1\",\"voice\":\"alloy\"}",
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST, "{}", missing.body);
    assert!(
        missing.body.contains("input is required"),
        "{}",
        missing.body
    );

    // Unsupported format names the formats that are supported.
    let wma = post_json(
        &app,
        "/v1/audio/speech",
        "{\"model\":\"tts-1\",\"input\":\"hello\",\"voice\":\"alloy\",\"response_format\":\"wma\"}",
    )
    .await;
    assert_eq!(wma.status, StatusCode::BAD_REQUEST, "{}", wma.body);
    assert!(wma.body.contains("wma"), "{}", wma.body);
    assert!(
        wma.body.contains("mp3") && wma.body.contains("wav"),
        "{}",
        wma.body
    );

    // Unknown voice is a validation error, not a silent default.
    let voice = post_json(
        &app,
        "/v1/audio/speech",
        "{\"input\":\"hello\",\"voice\":\"no-such-voice\"}",
    )
    .await;
    assert_eq!(voice.status, StatusCode::BAD_REQUEST, "{}", voice.body);
    assert!(voice.body.contains("unknown voice"), "{}", voice.body);
}

#[tokio::test]
async fn openai_surface_respects_require_auth() {
    let settings = {
        let mut settings = settings("openai-auth");
        settings.require_auth = true;
        settings
    };
    let state = init_state(settings).expect("state");
    let (_record, secret) = state
        .db
        .add_api_key("reader", &["read".to_string()])
        .expect("key");
    let app = build_app(state);

    // No unauthenticated hole on the OpenAI-compatible surface.
    let anonymous = get(&app, "/v1/models").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let anonymous_write = post_json(&app, "/v1/audio/speech", "{\"input\":\"hello\"}").await;
    assert_eq!(anonymous_write.status, StatusCode::UNAUTHORIZED);

    let bearer = format!("Bearer {secret}");
    let read = get_with(&app, "/v1/models", ("authorization", &bearer)).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
}

#[tokio::test]
async fn request_ids_correlate_and_metrics_are_exposed() {
    let app = app("observability");

    // A generated id is always present, with a timing header.
    let first = get(&app, "/healthz").await;
    assert_eq!(first.status, StatusCode::OK);
    let generated = first
        .headers
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .expect("generated request id");
    assert!(!generated.is_empty());
    assert!(first.headers.get("x-response-time-ms").is_some());

    // A sane client id is echoed so a caller can correlate its own logs.
    let echoed = send(
        &app,
        Request::builder()
            .uri("/healthz")
            .header("x-request-id", "edge-42_abc")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        echoed
            .headers
            .get("x-request-id")
            .and_then(|v| v.to_str().ok()),
        Some("edge-42_abc")
    );

    // Anything that could forge a log line or grow without bound is replaced.
    let hostile_value = "bad id with spaces and a much longer value than the limit".repeat(2);
    let hostile = send(
        &app,
        Request::builder()
            .uri("/healthz")
            .header("x-request-id", &hostile_value)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let replaced = hostile
        .headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("replacement id");
    assert_ne!(replaced, hostile_value);
    assert!(replaced.len() <= 64);

    // Prometheus text is served with the documented content type.
    let metrics = get(&app, "/api/v1/metrics").await;
    assert_eq!(metrics.status, StatusCode::OK, "{}", metrics.body);
    assert_eq!(
        metrics
            .headers
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("text/plain; version=0.0.4; charset=utf-8")
    );
    for series in [
        "notevoice_uptime_seconds",
        "notevoice_requests_total",
        "notevoice_responses_total{status=\"2xx\"}",
        "notevoice_inflight_requests",
        "notevoice_auth_failures_total",
        "notevoice_meetings",
    ] {
        assert!(
            metrics.body.contains(series),
            "missing {series}\n{}",
            metrics.body
        );
    }

    // Orchestrators can use the readiness alias.
    let ready = get(&app, "/readyz").await;
    assert_eq!(ready.status, StatusCode::OK, "{}", ready.body);
    assert!(ready.body.contains("\"draining\":false"));
    assert!(ready.body.contains("\"schema_version\":3"));
}

// ------------------------------------------------------------------ 0.3.0 --

async fn send_with_key(app: &Router, method: &str, uri: &str, secret: &str, body: &str) -> Reply {
    send(
        app,
        Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn write_keys_cannot_reach_the_operator_surface() {
    let mut settings = settings("adminscope");
    settings.require_auth = true;
    let state = init_state(settings).expect("state");
    let (_, writer) = state
        .db
        .add_api_key("writer", &["write".to_string()])
        .expect("key");
    let (_, admin) = state
        .db
        .add_api_key("ops", &["admin".to_string()])
        .expect("key");
    let app = build_app(state);

    // Before 0.3 a write key could mint a '*' key: privilege escalation.
    let mint = send_with_key(
        &app,
        "POST",
        "/api/v1/keys",
        &writer,
        r#"{"name":"x","scopes":["*"]}"#,
    )
    .await;
    assert_eq!(mint.status, StatusCode::FORBIDDEN, "{}", mint.body);
    let list = send_with_key(&app, "GET", "/api/v1/keys", &writer, "").await;
    assert_eq!(list.status, StatusCode::FORBIDDEN);
    let audit = send_with_key(&app, "GET", "/api/v1/audit", &writer, "").await;
    assert_eq!(audit.status, StatusCode::FORBIDDEN);
    let settings_write = send_with_key(
        &app,
        "PATCH",
        "/api/v1/settings",
        &writer,
        r#"{"values":{"a":"b"}}"#,
    )
    .await;
    assert_eq!(settings_write.status, StatusCode::FORBIDDEN);
    let install = send_with_key(
        &app,
        "POST",
        "/api/v1/hub/install",
        &writer,
        r#"{"id":"kokoro-82m-int8"}"#,
    )
    .await;
    assert_eq!(install.status, StatusCode::FORBIDDEN);
    let offline = send_with_key(
        &app,
        "POST",
        "/api/v1/hub/policy",
        &writer,
        r#"{"offline":true}"#,
    )
    .await;
    assert_eq!(offline.status, StatusCode::FORBIDDEN);

    // Ordinary work still flows with a write key, and catalogue reads with read.
    let meeting = send_with_key(
        &app,
        "POST",
        "/api/v1/meetings",
        &writer,
        r#"{"title":"ok"}"#,
    )
    .await;
    assert_eq!(meeting.status, StatusCode::CREATED, "{}", meeting.body);

    // An admin key can do both.
    let minted = send_with_key(
        &app,
        "POST",
        "/api/v1/keys",
        &admin,
        r#"{"name":"ci","scopes":["read"]}"#,
    )
    .await;
    assert_eq!(minted.status, StatusCode::CREATED, "{}", minted.body);
    let typo = send_with_key(
        &app,
        "POST",
        "/api/v1/keys",
        &admin,
        r#"{"name":"bad","scopes":["raed"]}"#,
    )
    .await;
    assert_eq!(typo.status, StatusCode::BAD_REQUEST);
    assert!(typo.body.contains("unknown scope"));
    let meeting = send_with_key(
        &app,
        "POST",
        "/api/v1/meetings",
        &admin,
        r#"{"title":"admin can write"}"#,
    )
    .await;
    assert_eq!(meeting.status, StatusCode::CREATED);
}

#[tokio::test]
async fn secret_settings_are_masked_on_read() {
    let app = app("masking");
    let saved = send(
        &app,
        Request::builder()
            .method("PATCH")
            .uri("/api/v1/settings")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"values":{"llm.anthropic.api_key":"sk-ant-very-secret-1234","llm.provider":"anthropic"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    assert!(!saved.body.contains("very-secret"));
    assert!(saved.body.contains("••••1234"));
    let read = get(&app, "/api/v1/settings").await;
    assert!(!read.body.contains("very-secret"));
    assert!(read.body.contains("\"llm.provider\":\"anthropic\""));

    // Sending the mask back unchanged keeps the stored secret.
    let echo = send(
        &app,
        Request::builder()
            .method("PATCH")
            .uri("/api/v1/settings")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"values":{"llm.anthropic.api_key":"••••1234"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(echo.status, StatusCode::OK);
    assert!(echo.body.contains("••••1234"));
}

#[tokio::test]
async fn hub_routes_report_an_unreachable_engine_clearly() {
    let app = app("hubdown");
    let catalog = get(&app, "/api/v1/hub/catalog?kind=stt").await;
    assert_eq!(
        catalog.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        catalog.body
    );
    assert!(
        catalog.body.contains("engine is unreachable"),
        "{}",
        catalog.body
    );
    assert!(
        !catalog.body.contains("127.0.0.1"),
        "internal address leaked: {}",
        catalog.body
    );
    let readiness = get(&app, "/api/v1/readiness").await;
    assert_eq!(readiness.status, StatusCode::OK);
    assert!(readiness.body.contains("\"engine_running\":false"));
    let pack = get(&app, "/api/v1/hub/packs/..%2F..%2Fetc%2Fpasswd").await;
    assert!(
        matches!(pack.status, StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND),
        "{}",
        pack.status
    );
    let legacy = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/models/whisper-base/download")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"url":"https://evil.example/payload.bin"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(legacy.status, StatusCode::BAD_REQUEST);
    assert!(legacy.body.contains("custom download URLs"));
}

#[tokio::test]
async fn calendar_import_upcoming_and_start_meeting() {
    let app = app("calendar");
    let start = chrono::Utc::now() + chrono::Duration::hours(2);
    let stamp = start.format("%Y%m%dT%H%M%SZ").to_string();
    let ics = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:sync-1\r\nSUMMARY:Pentest readout\r\nDTSTART:{stamp}\r\nDURATION:PT30M\r\nATTENDEE;CN=Priya:mailto:p@x.example\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let body = serde_json::json!({ "ics": ics }).to_string();
    let imported = post_json(&app, "/api/v1/calendar/import", &body).await;
    assert_eq!(imported.status, StatusCode::CREATED, "{}", imported.body);
    assert!(imported.body.contains("\"imported\":1"));
    // Re-importing the same file updates instead of duplicating.
    post_json(&app, "/api/v1/calendar/import", &body).await;
    let upcoming = get(&app, "/api/v1/calendar/upcoming?days=2").await;
    let parsed: serde_json::Value = serde_json::from_str(&upcoming.body).unwrap();
    let events = parsed["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["url"], "https://meet.google.com/abc-defg-hij");
    let id = events[0]["id"].as_str().unwrap();
    let started = post_json(&app, &format!("/api/v1/calendar/{id}/start"), "{}").await;
    assert_eq!(started.status, StatusCode::CREATED, "{}", started.body);
    assert!(started.body.contains("Pentest readout") && started.body.contains("Priya"));
    let again = post_json(&app, &format!("/api/v1/calendar/{id}/start"), "{}").await;
    assert_eq!(again.status, StatusCode::OK);
    assert!(again.body.contains("\"existing\":true"));
    let bad = post_json(&app, "/api/v1/calendar/import", r#"{"ics":"hello"}"#).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn presence_only_reports_known_meeting_apps() {
    let app = app("presence");
    let reply = get(&app, "/api/v1/presence").await;
    assert_eq!(reply.status, StatusCode::OK);
    let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
    assert!(body["apps"].is_array());
    assert!(
        !reply.body.contains("cargo"),
        "must not leak arbitrary processes"
    );
}

#[tokio::test]
async fn action_items_can_be_tracked_across_meetings() {
    let state = init_state(settings("actions")).expect("state");
    let meeting = state
        .db
        .create_meeting(&notevoice_core::models::NewMeeting {
            title: "Sprint review".into(),
            platform: None,
            language: None,
            started_at: None,
            participants: vec![],
            notes: None,
        })
        .unwrap();
    let actions = vec![
        notevoice_core::models::ActionItem {
            owner: "Priya".into(),
            task: "Send the audit report".into(),
            due: "Friday".into(),
        },
        notevoice_core::models::ActionItem {
            owner: "Arjun".into(),
            task: "Fix the WAF rule".into(),
            due: String::new(),
        },
    ];
    let summary = state
        .db
        .add_summary(&meeting.id, "standard", "local", "x", "# Notes", &actions)
        .unwrap();
    let app = build_app(state);
    let open = get(&app, "/api/v1/actions?status=open").await;
    assert!(open.body.contains("\"open\":2"), "{}", open.body);
    let done = send(
        &app,
        Request::builder()
            .method("PATCH")
            .uri(format!("/api/v1/actions/{}/1", summary.id))
            .header("content-type", "application/json")
            .body(Body::from(r#"{"status":"done"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
    let still_open = get(&app, "/api/v1/actions?status=open").await;
    assert!(still_open.body.contains("\"open\":1") && !still_open.body.contains("WAF rule"));
    let missing = send(
        &app,
        Request::builder()
            .method("PATCH")
            .uri(format!("/api/v1/actions/{}/9", summary.id))
            .header("content-type", "application/json")
            .body(Body::from(r#"{"status":"done"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn redaction_previews_applies_and_cleans_exports() {
    let state = init_state(settings("redact")).expect("state");
    let meeting = state
        .db
        .create_meeting(&notevoice_core::models::NewMeeting {
            title: "Client onboarding".into(),
            platform: None,
            language: None,
            started_at: None,
            participants: vec![],
            notes: None,
        })
        .unwrap();
    let app = build_app(state);
    let line = r#"{"start_ms":0,"end_ms":2000,"speaker":"Priya","text":"Send it to priya@client.example and bill card 4111 1111 1111 1111."}"#;
    let added = post_json(
        &app,
        &format!("/api/v1/meetings/{}/segments", meeting.id),
        line,
    )
    .await;
    assert!(added.status.is_success(), "{}", added.body);

    let plain = get(
        &app,
        &format!("/api/v1/meetings/{}/export?format=md", meeting.id),
    )
    .await;
    assert!(plain.body.contains("priya@client.example"));
    let clean = get(
        &app,
        &format!(
            "/api/v1/meetings/{}/export?format=md&redact=true",
            meeting.id
        ),
    )
    .await;
    assert!(
        !clean.body.contains("priya@client.example") && !clean.body.contains("4111"),
        "{}",
        clean.body
    );
    assert!(clean.body.contains("[EMAIL]") && clean.body.contains("[CARD]"));
    let only_email = get(
        &app,
        &format!(
            "/api/v1/meetings/{}/export?format=txt&redact=true&kinds=email",
            meeting.id
        ),
    )
    .await;
    assert!(only_email.body.contains("4111") && only_email.body.contains("[EMAIL]"));
    let bad_kind = get(
        &app,
        &format!(
            "/api/v1/meetings/{}/export?format=txt&redact=true&kinds=dna",
            meeting.id
        ),
    )
    .await;
    assert_eq!(bad_kind.status, StatusCode::BAD_REQUEST);

    let preview = post_json(
        &app,
        &format!("/api/v1/meetings/{}/redact", meeting.id),
        "{}",
    )
    .await;
    assert!(
        preview.body.contains("\"total\":2") && preview.body.contains("\"applied\":false"),
        "{}",
        preview.body
    );
    let still = get(&app, &format!("/api/v1/meetings/{}/segments", meeting.id)).await;
    assert!(
        still.body.contains("priya@client.example"),
        "preview must not write"
    );
    let applied = post_json(
        &app,
        &format!("/api/v1/meetings/{}/redact", meeting.id),
        r#"{"apply":true}"#,
    )
    .await;
    assert!(applied.body.contains("\"applied\":true"));
    let after = get(&app, &format!("/api/v1/meetings/{}/segments", meeting.id)).await;
    assert!(!after.body.contains("priya@client.example") && after.body.contains("[EMAIL]"));

    let text = post_json(
        &app,
        "/api/v1/redact",
        r#"{"text":"key AKIAIOSFODNN7EXAMPLE"}"#,
    )
    .await;
    assert!(text.body.contains("[AWS KEY]"), "{}", text.body);

    // The same tool is available to agents over MCP.
    let mcp = post_json(
        &app,
        "/mcp",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"notevoice_redact","arguments":{"text":"mail a@b.io"}}}"#,
    )
    .await;
    assert!(mcp.body.contains("[EMAIL]"), "{}", mcp.body);
    let tools = post_json(
        &app,
        "/mcp",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    )
    .await;
    for tool in [
        "notevoice_list_actions",
        "notevoice_upcoming_meetings",
        "notevoice_readiness",
        "notevoice_dub_status",
    ] {
        assert!(tools.body.contains(tool), "{tool} missing");
    }
}

#[tokio::test]
async fn loopback_trust_refuses_dns_rebinding_and_cross_site_posts() {
    let app = app("rebinding");
    // The console and local tools name this machine: trusted.
    for host in ["127.0.0.1:17493", "localhost:17493", "[::1]:17493"] {
        let ok = get_with(&app, "/api/v1/meetings", ("host", host)).await;
        assert_eq!(ok.status, StatusCode::OK, "{host}");
    }
    // A rebound attacker page still sends its own host name.
    let rebound = get_with(&app, "/api/v1/meetings", ("host", "attacker.example:17493")).await;
    assert_eq!(rebound.status, StatusCode::FORBIDDEN);
    assert!(
        rebound.body.contains("NOTEVOICE_ALLOWED_HOSTS"),
        "{}",
        rebound.body
    );

    // A cross-site form post (no preflight) to a multipart endpoint.
    let csrf = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/meetings")
            .header("host", "127.0.0.1:17493")
            .header("origin", "https://attacker.example")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"title":"x"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(csrf.status, StatusCode::FORBIDDEN);
    let fetch_meta = send(
        &app,
        Request::builder()
            .uri("/api/v1/meetings")
            .header("host", "127.0.0.1:17493")
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(fetch_meta.status, StatusCode::FORBIDDEN);

    // The console posting to its own origin is fine.
    let same = send(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/meetings")
            .header("host", "127.0.0.1:17493")
            .header("origin", "http://127.0.0.1:17493")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"title":"Standup"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(same.status, StatusCode::CREATED, "{}", same.body);
}

#[tokio::test]
async fn reverse_proxy_hosts_can_be_allowed() {
    let mut settings = settings("proxyhost");
    settings.allowed_hosts = vec!["notes.internal".to_string()];
    let app = build_app(init_state(settings).expect("state"));
    let ok = get_with(&app, "/api/v1/meetings", ("host", "notes.internal")).await;
    assert_eq!(ok.status, StatusCode::OK);
    let other = get_with(&app, "/api/v1/meetings", ("host", "notes.internal.evil")).await;
    assert_eq!(other.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn openai_voice_listing_includes_presets_and_aliases() {
    let app = app("oaivoices");
    let reply = get(&app, "/v1/audio/voices").await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
    let data = body["data"].as_array().unwrap();
    assert!(
        data.iter()
            .any(|v| v["type"] == "preset" && v["name"] == "af_heart"),
        "{}",
        reply.body
    );
    assert!(data
        .iter()
        .any(|v| v["id"] == "alloy" && v["type"] == "openai-alias"));
}

#[tokio::test]
async fn organisation_servers_isolate_each_users_data() {
    let mut settings = settings("isolation");
    settings.require_auth = true;
    settings.isolate_users = true;
    let state = init_state(settings).expect("state");
    let write = vec!["write".to_string()];
    let (_, alice) = state.db.add_api_key("alice@corp.example", &write).unwrap();
    let (_, bob) = state.db.add_api_key("bob@corp.example", &write).unwrap();
    let (_, admin) = state
        .db
        .add_api_key("it-admin", &["admin".to_string()])
        .unwrap();
    let app = build_app(state);

    let created = send_with_key(
        &app,
        "POST",
        "/api/v1/meetings",
        &alice,
        r#"{"title":"Alice 1:1","notes":"salary review"}"#,
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let meeting: serde_json::Value = serde_json::from_str(&created.body).unwrap();
    let id = meeting["id"].as_str().unwrap().to_string();

    // Alice sees her meeting; Bob sees nothing and cannot reach it by id.
    let mine = send_with_key(&app, "GET", "/api/v1/meetings", &alice, "").await;
    assert!(mine.body.contains("Alice 1:1"));
    let theirs = send_with_key(&app, "GET", "/api/v1/meetings", &bob, "").await;
    assert!(!theirs.body.contains("Alice 1:1"), "{}", theirs.body);
    for (method, path, body) in [
        ("GET", format!("/api/v1/meetings/{id}"), ""),
        ("GET", format!("/api/v1/meetings/{id}/export?format=md"), ""),
        (
            "PATCH",
            format!("/api/v1/meetings/{id}"),
            r#"{"title":"pwned"}"#,
        ),
        ("DELETE", format!("/api/v1/meetings/{id}"), ""),
        ("GET", format!("/api/v1/meetings/{id}/summaries"), ""),
    ] {
        let reply = send_with_key(&app, method, &path, &bob, body).await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "{method} {path}: {}",
            reply.body
        );
    }
    // Same answer as a missing id: no existence oracle.
    let missing = send_with_key(&app, "GET", "/api/v1/meetings/does-not-exist", &bob, "").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let search = send_with_key(&app, "GET", "/api/v1/search?q=salary", &bob, "").await;
    assert!(!search.body.contains("Alice"), "{}", search.body);

    // MCP tools honour the same boundary.
    let mcp = send_with_key(
        &app,
        "POST",
        "/mcp",
        &bob,
        &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"notevoice_get_transcript","arguments":{{"meeting_id":"{id}"}}}}}}"#),
    )
    .await;
    assert!(mcp.body.contains("meeting not found"), "{}", mcp.body);

    // A cloned voice is personal: Bob cannot speak with Alice's voice.
    let voice = send_with_key(
        &app,
        "POST",
        "/api/v1/voices",
        &alice,
        r#"{"name":"Alice clone"}"#,
    )
    .await;
    assert_eq!(voice.status, StatusCode::CREATED, "{}", voice.body);
    let voice_id = serde_json::from_str::<serde_json::Value>(&voice.body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let speak = send_with_key(
        &app,
        "POST",
        "/api/v1/tts",
        &bob,
        &format!(r#"{{"text":"hi","voice_id":"{voice_id}"}}"#),
    )
    .await;
    assert_eq!(speak.status, StatusCode::NOT_FOUND, "{}", speak.body);
    let voices = send_with_key(&app, "GET", "/api/v1/voices", &bob, "").await;
    assert!(!voices.body.contains("Alice clone"));
    // Shared presets are visible but read-only to non-admins.
    let presets: serde_json::Value = serde_json::from_str(&voices.body).unwrap();
    let preset = presets["voices"][0]["id"].as_str().unwrap().to_string();
    let rename = send_with_key(
        &app,
        "PATCH",
        &format!("/api/v1/voices/{preset}"),
        &bob,
        r#"{"name":"x"}"#,
    )
    .await;
    assert_eq!(rename.status, StatusCode::FORBIDDEN, "{}", rename.body);

    // The admin key sees everything.
    let all = send_with_key(&app, "GET", &format!("/api/v1/meetings/{id}"), &admin, "").await;
    assert_eq!(all.status, StatusCode::OK);
}

#[tokio::test]
async fn story_clips_and_voice_samples_are_bound_to_their_parent() {
    let app = app("parentbinding");
    let story_a = post_json(&app, "/api/v1/stories", r#"{"title":"A"}"#).await;
    let story_b = post_json(&app, "/api/v1/stories", r#"{"title":"B"}"#).await;
    let a: serde_json::Value = serde_json::from_str(&story_a.body).unwrap();
    let b: serde_json::Value = serde_json::from_str(&story_b.body).unwrap();
    let (a, b) = (
        a["story"]["id"].as_str().unwrap().to_string(),
        b["story"]["id"].as_str().unwrap().to_string(),
    );
    let clip = post_json(
        &app,
        &format!("/api/v1/stories/{b}/clips"),
        r#"{"text":"belongs to B"}"#,
    )
    .await;
    assert_eq!(clip.status, StatusCode::CREATED, "{}", clip.body);
    let clip_id = serde_json::from_str::<serde_json::Value>(&clip.body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Editing B's clip through story A's URL is refused.
    let cross = send(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/stories/{a}/clips/{clip_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(cross.status, StatusCode::NOT_FOUND, "{}", cross.body);
}
