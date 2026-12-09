//! Key handling and privacy helpers.
//!
//! Keys are only ever persisted as SHA-256 hashes, comparisons are constant
//! time, and the audit log never records secret material.

use sha2::{Digest, Sha256};

pub fn hash_key(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"notevoice-key-v1:");
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Scopes form a ladder: `admin` ⊃ `write` ⊃ `read`; `*` is everything.
///
/// `admin` guards the operator surface: API keys, settings, the audit log,
/// model installs and offline mode. Before 0.3 any `write` key could mint a
/// `*` key; now only an admin key (or loopback trust) can.
pub fn has_scope(scopes: &[String], needed: &str) -> bool {
    scopes.iter().any(|s| {
        s == "*"
            || s == needed
            || (s == "write" && needed == "read")
            || (s == "admin" && matches!(needed, "read" | "write"))
    })
}

pub const KNOWN_SCOPES: [&str; 4] = ["read", "write", "admin", "*"];

/// Rejects unknown scope names so a typo cannot silently create a useless key.
pub fn validate_scopes(scopes: &[String]) -> Result<(), String> {
    for scope in scopes {
        if !KNOWN_SCOPES.contains(&scope.as_str()) {
            return Err(format!(
                "unknown scope '{scope}' (use read, write, admin or *)"
            ));
        }
    }
    Ok(())
}

/// Settings whose values are secrets (cloud API keys, webhook secrets).
pub fn is_secret_setting(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.ends_with("api_key")
        || key.ends_with("_secret")
        || key.ends_with(".secret")
        || key.ends_with("token")
}

/// What a secret setting looks like when read back: never the value itself.
pub fn mask_secret(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let tail: String = value
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if value.chars().count() <= 8 {
        "••••".to_string()
    } else {
        format!("••••{tail}")
    }
}

/// Generates a readable high-entropy key: `nv_<32 hex chars>`.
///
/// Credentials must come from the operating system CSPRNG. Clock and address
/// entropy is guessable (and identical across forked processes), so a key is
/// never derived from it.
pub fn generate_key() -> String {
    let mut bytes = [0u8; 16];
    if let Err(error) = getrandom::fill(&mut bytes) {
        panic!("cannot generate an API key: the operating system RNG failed ({error})");
    }
    let mut out = String::from("nv_");
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Whether `ip` falls inside one of `ranges` (`10.0.0.0/8`, `fd00::/8`, a
/// bare address). Malformed entries match nothing.
pub fn ip_in_ranges(ip: std::net::IpAddr, ranges: &[String]) -> bool {
    use std::net::IpAddr;
    ranges.iter().any(|range| {
        let (base, bits) = match range.split_once('/') {
            Some((base, bits)) => match bits.trim().parse::<u32>() {
                Ok(bits) => (base.trim(), Some(bits)),
                Err(_) => return false,
            },
            None => (range.trim(), None),
        };
        let Ok(base) = base.parse::<IpAddr>() else {
            return false;
        };
        match (ip, base) {
            (IpAddr::V4(ip), IpAddr::V4(base)) => {
                let bits = bits.unwrap_or(32).min(32);
                let mask = if bits == 0 {
                    0
                } else {
                    u32::MAX << (32 - bits)
                };
                u32::from(ip) & mask == u32::from(base) & mask
            }
            (IpAddr::V6(ip), IpAddr::V6(base)) => {
                let bits = bits.unwrap_or(128).min(128);
                let mask = if bits == 0 {
                    0
                } else {
                    u128::MAX << (128 - bits)
                };
                u128::from(ip) & mask == u128::from(base) & mask
            }
            _ => false,
        }
    })
}

/// The real client address of a request.
///
/// Only when the TCP peer is a configured trusted proxy is `X-Forwarded-For`
/// consulted, and then from the right: the first hop that is not itself a
/// trusted proxy is the client. Anything a client writes into the header
/// itself sits further left and is ignored, so it cannot be spoofed.
pub fn client_ip(
    peer: std::net::IpAddr,
    forwarded_for: Option<&str>,
    trusted: &[String],
) -> std::net::IpAddr {
    if trusted.is_empty() || !ip_in_ranges(peer, trusted) {
        return peer;
    }
    let Some(header) = forwarded_for else {
        return peer;
    };
    for hop in header.rsplit(',') {
        match hop.trim().parse::<std::net::IpAddr>() {
            Ok(ip) if ip_in_ranges(ip, trusted) => continue,
            Ok(ip) => return ip,
            Err(_) => return peer,
        }
    }
    peer
}

/// True when the peer address is loopback (used to allow trusted local use
/// without an API key, while requiring keys for network deployments).
pub fn is_loopback(addr: Option<std::net::SocketAddr>) -> bool {
    match addr {
        Some(a) => a.ip().is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    fn s(list: &[&str]) -> Vec<String> {
        list.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn scope_ladder() {
        assert!(has_scope(&s(&["admin"]), "write"));
        assert!(has_scope(&s(&["admin"]), "read"));
        assert!(has_scope(&s(&["write"]), "read"));
        assert!(!has_scope(&s(&["write"]), "admin"));
        assert!(!has_scope(&s(&["read"]), "write"));
        assert!(has_scope(&s(&["*"]), "admin"));
    }

    #[test]
    fn scopes_are_validated() {
        assert!(validate_scopes(&s(&["read", "admin"])).is_ok());
        assert!(validate_scopes(&s(&["root"])).is_err());
    }

    #[test]
    fn secrets_are_masked() {
        assert!(is_secret_setting("llm.anthropic.api_key"));
        assert!(is_secret_setting("webhook_secret"));
        assert!(!is_secret_setting("llm.provider"));
        assert_eq!(mask_secret("sk-ant-0123456789abcd"), "••••abcd");
        assert_eq!(mask_secret("short"), "••••");
        assert_eq!(mask_secret(""), "");
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::{client_ip, ip_in_ranges};

    #[test]
    fn cidr_matching() {
        let ranges = vec![
            "172.16.0.0/12".to_string(),
            "fd00::/8".to_string(),
            "10.1.2.3".to_string(),
        ];
        assert!(ip_in_ranges("172.20.0.5".parse().unwrap(), &ranges));
        assert!(!ip_in_ranges("172.32.0.1".parse().unwrap(), &ranges));
        assert!(ip_in_ranges("fd12::1".parse().unwrap(), &ranges));
        assert!(ip_in_ranges("10.1.2.3".parse().unwrap(), &ranges));
        assert!(!ip_in_ranges("10.1.2.4".parse().unwrap(), &ranges));
        assert!(!ip_in_ranges(
            "10.0.0.1".parse().unwrap(),
            &["bogus/8".to_string()]
        ));
    }

    #[test]
    fn forwarded_for_is_read_from_the_right_and_only_from_trusted_peers() {
        let trusted = vec!["172.18.0.0/16".to_string()];
        let proxy = "172.18.0.2".parse().unwrap();
        // Client 203.0.113.9 behind Caddy; the spoofed 1.1.1.1 is ignored.
        assert_eq!(
            client_ip(proxy, Some("1.1.1.1, 203.0.113.9"), &trusted).to_string(),
            "203.0.113.9"
        );
        // An untrusted peer cannot claim another address.
        let direct = "198.51.100.7".parse().unwrap();
        assert_eq!(client_ip(direct, Some("1.1.1.1"), &trusted), direct);
        // No proxies configured: the header is never read.
        assert_eq!(client_ip(proxy, Some("203.0.113.9"), &[]), proxy);
    }
}
