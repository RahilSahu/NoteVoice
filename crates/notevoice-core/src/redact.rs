//! PII and secret redaction for transcripts, summaries and exports.
//!
//! Detectors are pattern-based with checksums where the format has one, so
//! a random 16-digit number is not called a card unless it passes Luhn, and
//! a 12-digit number is not called an Aadhaar unless it passes Verhoeff.
//! Matches become typed placeholders (`[EMAIL]`, `[CARD]`, …) so the text
//! stays readable. Runs entirely in-process; nothing is sent anywhere.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    PrivateKey,
    Jwt,
    AwsKey,
    GithubToken,
    ApiKey,
    Password,
    Email,
    Iban,
    Card,
    Aadhaar,
    Pan,
    Ssn,
    Phone,
    Ip,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::PrivateKey => "[PRIVATE KEY]",
            Kind::Jwt => "[TOKEN]",
            Kind::AwsKey => "[AWS KEY]",
            Kind::GithubToken => "[GITHUB TOKEN]",
            Kind::ApiKey => "[API KEY]",
            Kind::Password => "[PASSWORD]",
            Kind::Email => "[EMAIL]",
            Kind::Iban => "[IBAN]",
            Kind::Card => "[CARD]",
            Kind::Aadhaar => "[AADHAAR]",
            Kind::Pan => "[PAN]",
            Kind::Ssn => "[SSN]",
            Kind::Phone => "[PHONE]",
            Kind::Ip => "[IP]",
        }
    }

    pub fn all() -> &'static [Kind] {
        &[
            Kind::PrivateKey,
            Kind::Jwt,
            Kind::AwsKey,
            Kind::GithubToken,
            Kind::ApiKey,
            Kind::Password,
            Kind::Email,
            Kind::Iban,
            Kind::Card,
            Kind::Aadhaar,
            Kind::Pan,
            Kind::Ssn,
            Kind::Phone,
            Kind::Ip,
        ]
    }

    pub fn parse(value: &str) -> Option<Kind> {
        Kind::all().iter().copied().find(|kind| {
            serde_json::to_value(kind)
                .ok()
                .and_then(|v| v.as_str().map(|s| s == value))
                .unwrap_or(false)
        })
    }
}

struct Detector {
    kind: Kind,
    regex: Regex,
    check: Option<fn(&str) -> bool>,
}

fn digits(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_digit()).collect()
}

pub fn luhn(text: &str) -> bool {
    let digits = digits(text);
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let mut sum = 0u32;
    for (index, c) in digits.chars().rev().enumerate() {
        let mut value = c.to_digit(10).unwrap_or(0);
        if index % 2 == 1 {
            value *= 2;
            if value > 9 {
                value -= 9;
            }
        }
        sum += value;
    }
    sum.is_multiple_of(10)
}

/// Verhoeff checksum (used by Aadhaar numbers).
pub fn verhoeff(text: &str) -> bool {
    const D: [[u8; 10]; 10] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        [1, 2, 3, 4, 0, 6, 7, 8, 9, 5],
        [2, 3, 4, 0, 1, 7, 8, 9, 5, 6],
        [3, 4, 0, 1, 2, 8, 9, 5, 6, 7],
        [4, 0, 1, 2, 3, 9, 5, 6, 7, 8],
        [5, 9, 8, 7, 6, 0, 4, 3, 2, 1],
        [6, 5, 9, 8, 7, 1, 0, 4, 3, 2],
        [7, 6, 5, 9, 8, 2, 1, 0, 4, 3],
        [8, 7, 6, 5, 9, 3, 2, 1, 0, 4],
        [9, 8, 7, 6, 5, 4, 3, 2, 1, 0],
    ];
    const P: [[u8; 10]; 8] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        [1, 5, 7, 6, 2, 8, 3, 0, 9, 4],
        [5, 8, 0, 3, 7, 9, 6, 1, 4, 2],
        [8, 9, 1, 6, 0, 4, 3, 5, 2, 7],
        [9, 4, 5, 3, 1, 2, 6, 8, 7, 0],
        [4, 2, 8, 6, 5, 7, 3, 9, 0, 1],
        [2, 7, 9, 3, 8, 0, 6, 4, 1, 5],
        [7, 0, 4, 6, 9, 1, 3, 2, 5, 8],
    ];
    let digits = digits(text);
    if digits.len() != 12 || digits.starts_with('0') || digits.starts_with('1') {
        return false;
    }
    let mut check = 0usize;
    for (index, c) in digits.chars().rev().enumerate() {
        let value = c.to_digit(10).unwrap_or(0) as usize;
        check = D[check][P[index % 8][value] as usize] as usize;
    }
    check == 0
}

fn iban(text: &str) -> bool {
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    if !(15..=34).contains(&compact.len()) {
        return false;
    }
    let rearranged = format!("{}{}", &compact[4..], &compact[..4]);
    let mut remainder = 0u32;
    for c in rearranged.chars() {
        let value = if c.is_ascii_digit() {
            c.to_digit(10).unwrap_or(0)
        } else if c.is_ascii_alphabetic() {
            c as u32 - 'A' as u32 + 10
        } else {
            return false;
        };
        let width = if value >= 10 { 100 } else { 10 };
        remainder = (remainder * width + value) % 97;
    }
    remainder == 1
}

fn ipv4(text: &str) -> bool {
    text.split('.').all(|part| part.parse::<u8>().is_ok())
        && text != "0.0.0.0"
        && !text.starts_with("127.")
}

fn detectors() -> &'static Vec<Detector> {
    static CELL: OnceLock<Vec<Detector>> = OnceLock::new();
    CELL.get_or_init(|| {
        let r = |pattern: &str| Regex::new(pattern).expect("valid redaction pattern");
        vec![
            Detector { kind: Kind::PrivateKey, regex: r(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----"), check: None },
            Detector { kind: Kind::Jwt, regex: r(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b"), check: None },
            Detector { kind: Kind::AwsKey, regex: r(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"), check: None },
            Detector { kind: Kind::GithubToken, regex: r(r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})\b"), check: None },
            Detector { kind: Kind::ApiKey, regex: r(r"\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}|xox[abpr]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{35}|nv_[0-9a-f]{32}|hf_[A-Za-z0-9]{30,})\b"), check: None },
            Detector { kind: Kind::Password, regex: r(r"(?i)\b(?:password|passwd|pwd|passcode|pin)\s*(?:is|:|=)\s*\S{4,}"), check: None },
            Detector { kind: Kind::Email, regex: r(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b"), check: None },
            Detector { kind: Kind::Iban, regex: r(r"\b[A-Z]{2}\d{2}(?:\s?[A-Z0-9]{4}){2,7}(?:\s?[A-Z0-9]{1,3})?\b"), check: Some(iban) },
            Detector { kind: Kind::Card, regex: r(r"\b(?:\d[ -]?){12,18}\d\b"), check: Some(luhn) },
            Detector { kind: Kind::Aadhaar, regex: r(r"\b[2-9]\d{3}[ -]?\d{4}[ -]?\d{4}\b"), check: Some(verhoeff) },
            Detector { kind: Kind::Pan, regex: r(r"\b[A-Z]{3}[ABCFGHLJPT][A-Z]\d{4}[A-Z]\b"), check: None },
            Detector { kind: Kind::Ssn, regex: r(r"\b(?:00[1-9]|0[1-9]\d|[1-578]\d{2}|6[0-57-9]\d|66[0-57-9])-(?:0[1-9]|[1-9]\d)-(?:000[1-9]|00[1-9]\d|0[1-9]\d{2}|[1-9]\d{3})\b"), check: None },
            Detector { kind: Kind::Phone, regex: r(r"(?:\+\d{1,3}[\s.-]?)?(?:\(\d{2,4}\)[\s.-]?)?\b(?:\d{5}[\s.-]?\d{5}|\d{3,4}[\s.-]?\d{3,4}[\s.-]?\d{3,4})\b"), check: Some(phone) },
            Detector { kind: Kind::Ip, regex: r(r"\b(?:\d{1,3}\.){3}\d{1,3}\b"), check: Some(ipv4) },
        ]
    })
}

fn phone(text: &str) -> bool {
    let count = digits(text).len();
    (10..=13).contains(&count)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub counts: BTreeMap<String, usize>,
    pub total: usize,
}

impl Report {
    fn add(&mut self, kind: Kind) {
        let key = serde_json::to_value(kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        *self.counts.entry(key).or_insert(0) += 1;
        self.total += 1;
    }

    pub fn merge(&mut self, other: &Report) {
        for (key, count) in &other.counts {
            *self.counts.entry(key.clone()).or_insert(0) += count;
        }
        self.total += other.total;
    }
}

/// Redacts every enabled kind (all kinds when `kinds` is empty).
pub fn redact(text: &str, kinds: &[Kind]) -> (String, Report) {
    let mut report = Report::default();
    let mut current = text.to_string();
    for detector in detectors() {
        if !kinds.is_empty() && !kinds.contains(&detector.kind) {
            continue;
        }
        let mut out = String::with_capacity(current.len());
        let mut last = 0;
        for found in detector.regex.find_iter(&current) {
            if let Some(check) = detector.check {
                if !check(found.as_str()) {
                    continue;
                }
            }
            if detector.kind == Kind::Ip {
                // "version 1.2.3.4" / "v1.2.3.4" is a version, not a host.
                let before = current[..found.start()].to_ascii_lowercase();
                let tail = before.trim_end();
                if tail.ends_with("version")
                    || tail.ends_with("ver")
                    || before.ends_with('v')
                    || tail.ends_with("release")
                {
                    continue;
                }
            }
            out.push_str(&current[last..found.start()]);
            out.push_str(detector.kind.label());
            report.add(detector.kind);
            last = found.end();
        }
        out.push_str(&current[last..]);
        current = out;
    }
    (current, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksummed_identifiers() {
        assert!(luhn("4111 1111 1111 1111"));
        assert!(!luhn("4111 1111 1111 1112"));
        assert!(verhoeff("2345 6789 0124"));
        assert!(!verhoeff("2345 6789 0123"));
        assert!(iban("GB82 WEST 1234 5698 7654 32"));
        assert!(!iban("GB82 WEST 1234 5698 7654 33"));
    }

    #[test]
    fn redacts_people_data_and_secrets() {
        let text = "Mail priya.shah@example.com or call +91 98765 43210. Card 4111-1111-1111-1111, \
                    aadhaar 2345 6789 0124, PAN ABCPE1234F, SSN 123-45-6789, host 10.20.30.40. \
                    Key AKIAIOSFODNN7EXAMPLE and ghp_abcdefghijklmnopqrstuvwxyz0123456789, the password is Hunter2!";
        let (clean, report) = redact(text, &[]);
        for secret in [
            "priya.shah@",
            "98765",
            "4111",
            "2345 6789",
            "ABCPE1234F",
            "123-45-6789",
            "10.20.30.40",
            "AKIA",
            "ghp_",
            "Hunter2",
        ] {
            assert!(!clean.contains(secret), "{secret} leaked: {clean}");
        }
        for label in [
            "[EMAIL]",
            "[PHONE]",
            "[CARD]",
            "[AADHAAR]",
            "[PAN]",
            "[SSN]",
            "[IP]",
            "[AWS KEY]",
            "[GITHUB TOKEN]",
            "[PASSWORD]",
        ] {
            assert!(clean.contains(label), "{label} missing: {clean}");
        }
        assert_eq!(report.total, 10, "{report:?}");
    }

    #[test]
    fn ordinary_numbers_survive() {
        let text = "We closed 1234567890123456 tickets in Q3 2026, version 1.2.3.4 of the agent, room 404.";
        let (clean, report) = redact(text, &[Kind::Card, Kind::Ip, Kind::Aadhaar]);
        assert_eq!(report.total, 0, "{clean}");
        assert_eq!(clean, text);
    }

    #[test]
    fn kinds_can_be_selected() {
        let (clean, report) = redact("a@b.io 4111111111111111", &[Kind::Email]);
        assert_eq!(clean, "[EMAIL] 4111111111111111");
        assert_eq!(report.counts.get("email"), Some(&1));
        assert_eq!(Kind::parse("api_key"), Some(Kind::ApiKey));
    }
}
