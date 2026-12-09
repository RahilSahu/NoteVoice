//! Webhook fan-out (Meetily Pro parity).
//!
//! Best-effort, local-first delivery: operators point NoteVoice at one or
//! more HTTP(S) sinks with `NOTEVOICE_WEBHOOK_URLS` (comma-separated).
//! Loopback and LAN targets are deliberately allowed — the primary use is
//! another service on the same host or home/office network, which is the
//! opposite of the SSRF posture for user-supplied URLs.
//!
//! Delivery never fails the request that produced the event: it runs in a
//! spawned task, uses a short timeout, and failures are only logged and
//! written to the audit log (when a database handle is attached).
//!
//! When `NOTEVOICE_WEBHOOK_SECRET` is set, every delivery carries
//! `X-NoteVoice-Signature: sha256=<hex HMAC-SHA256 of the raw body>`.

use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::db::Db;
use crate::models::now;

pub const EVENT_GENERATION_COMPLETED: &str = "generation.completed";
pub const EVENT_GENERATION_FAILED: &str = "generation.failed";
pub const EVENT_MEETING_SUMMARIZED: &str = "meeting.summarized";

const DELIVERY_TIMEOUT: Duration = Duration::from_secs(5);

/// Parses the `NOTEVOICE_WEBHOOK_URLS` value: comma-separated http/https
/// URLs. Entries that are not http/https URLs are dropped (and logged by the
/// caller-visible count difference), never silently rewritten.
pub fn parse_webhook_urls(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|entry| entry.trim().to_string())
        .filter(|entry| is_valid_webhook_url(entry))
        .collect()
}

pub fn is_valid_webhook_url(candidate: &str) -> bool {
    let Some(rest) = candidate
        .strip_prefix("http://")
        .or_else(|| candidate.strip_prefix("https://"))
    else {
        return false;
    };
    !rest.is_empty()
        && !rest.chars().any(char::is_whitespace)
        && rest
            .split(['/', '?', '#'])
            .next()
            .map(|host| !host.is_empty())
            .unwrap_or(false)
}

/// HMAC-SHA256 (RFC 2104) built on the workspace's existing `sha2`
/// dependency, so no new crate is needed for webhook signing.
pub fn hmac_sha256_hex(secret: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut key = if secret.len() > BLOCK {
        Sha256::digest(secret).to_vec()
    } else {
        secret.to_vec()
    };
    key.resize(BLOCK, 0);
    let inner_pad: Vec<u8> = key.iter().map(|byte| byte ^ 0x36).collect();
    let outer_pad: Vec<u8> = key.iter().map(|byte| byte ^ 0x5c).collect();

    let mut inner = Sha256::new();
    inner.update(&inner_pad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(&outer_pad);
    outer.update(inner_digest);
    let digest = outer.finalize();

    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Value of the `X-NoteVoice-Signature` header for `body`.
pub fn signature_header(secret: &str, body: &[u8]) -> String {
    format!("sha256={}", hmac_sha256_hex(secret.as_bytes(), body))
}

/// The wire payload for one event: exactly `{event, id, timestamp}`.
pub fn build_payload(event: &str, id: &str) -> Value {
    json!({
        "event": event,
        "id": id,
        "timestamp": now(),
    })
}

/// Serialised payload body (the exact bytes that are signed and sent).
pub fn payload_body(event: &str, id: &str) -> Vec<u8> {
    serde_json::to_vec(&build_payload(event, id)).unwrap_or_default()
}

#[derive(Clone, Default)]
pub struct Webhooks {
    urls: Vec<String>,
    secret: String,
    db: Option<Db>,
    client: reqwest::Client,
}

impl Webhooks {
    pub fn new(urls: Vec<String>, secret: impl Into<String>, db: Option<Db>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(DELIVERY_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            urls,
            secret: secret.into(),
            db,
            client,
        }
    }

    pub fn from_settings(settings: &crate::config::Settings, db: Option<Db>) -> Self {
        Self::new(
            settings.webhook_urls.clone(),
            settings.webhook_secret.clone(),
            db,
        )
    }

    pub fn is_enabled(&self) -> bool {
        !self.urls.is_empty()
    }

    pub fn urls(&self) -> &[String] {
        &self.urls
    }

    /// Queues a best-effort delivery. Returns immediately; a no-op when no
    /// URLs are configured or when called outside a Tokio runtime.
    pub fn fire(&self, event: &str, id: &str) {
        if !self.is_enabled() {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            tracing::debug!(event, id, "webhook skipped: no tokio runtime");
            return;
        }
        let this = self.clone();
        let event = event.to_string();
        let id = id.to_string();
        tokio::spawn(async move {
            this.deliver(&event, &id).await;
        });
    }

    /// Delivers one event to every configured URL. Never returns an error:
    /// failures are logged and audited, successes are only logged at debug.
    pub async fn deliver(&self, event: &str, id: &str) {
        if !self.is_enabled() {
            return;
        }
        let body = payload_body(event, id);
        for url in &self.urls {
            let mut request = self
                .client
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header("X-NoteVoice-Event", event);
            if !self.secret.is_empty() {
                request = request.header(
                    "X-NoteVoice-Signature",
                    signature_header(&self.secret, &body),
                );
            }
            match request.body(body.clone()).send().await {
                Ok(response) if response.status().is_success() => {
                    tracing::debug!(url, event, id, "webhook delivered");
                }
                Ok(response) => {
                    self.note_failure(
                        url,
                        event,
                        id,
                        &format!("sink answered {}", response.status()),
                    );
                }
                Err(error) => {
                    self.note_failure(url, event, id, &format!("{error}"));
                }
            }
        }
    }

    fn note_failure(&self, url: &str, event: &str, id: &str, detail: &str) {
        tracing::warn!(url, event, id, detail, "webhook delivery failed");
        if let Some(db) = &self.db {
            // Audit is itself best-effort: a locked database must not turn a
            // failed webhook into a failed user request.
            let _ = db.add_audit(
                "webhook",
                "webhook.failed",
                id,
                &format!("{event} -> {url}: {detail}"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc4231_test_case_1() {
        // RFC 4231 case 1: key = 20 x 0x0b, data = "Hi There".
        let key = [0x0b_u8; 20];
        assert_eq!(
            hmac_sha256_hex(&key, b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn hmac_matches_rfc4231_test_case_2() {
        // RFC 4231 case 2: key = "Jefe".
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn signature_header_is_prefixed_and_deterministic() {
        let body = br#"{"event":"generation.completed","id":"g1","timestamp":"t"}"#;
        let header = signature_header("s3cret", body);
        assert!(header.starts_with("sha256="), "{header}");
        assert_eq!(header.len(), "sha256=".len() + 64);
        assert_eq!(header, signature_header("s3cret", body));
        assert_ne!(header, signature_header("other", body));
    }

    #[test]
    fn payload_has_exactly_event_id_timestamp() {
        let payload = build_payload("meeting.summarized", "m-1");
        assert_eq!(payload["event"], "meeting.summarized");
        assert_eq!(payload["id"], "m-1");
        assert!(payload["timestamp"].is_string());
        let object = payload.as_object().expect("object payload");
        assert_eq!(object.len(), 3, "payload keys: {object:?}");
    }

    #[test]
    fn urls_are_parsed_and_validated() {
        let urls = parse_webhook_urls(
            " http://127.0.0.1:9000/hook, https://hooks.example.com/nv , ftp://nope, , http://192.168.1.10:8080/x ",
        );
        assert_eq!(
            urls,
            vec![
                "http://127.0.0.1:9000/hook".to_string(),
                "https://hooks.example.com/nv".to_string(),
                "http://192.168.1.10:8080/x".to_string(),
            ]
        );
        assert!(parse_webhook_urls("").is_empty());
        assert!(!is_valid_webhook_url("http://"));
        assert!(!is_valid_webhook_url("https://exa mple.com"));
    }

    #[tokio::test]
    async fn disabled_webhooks_deliver_nothing_and_never_error() {
        let hooks = Webhooks::default();
        assert!(!hooks.is_enabled());
        hooks.deliver(EVENT_GENERATION_COMPLETED, "g-1").await;
        hooks.fire(EVENT_GENERATION_FAILED, "g-1");
    }
}
