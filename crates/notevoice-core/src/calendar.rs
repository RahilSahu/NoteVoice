//! Local calendar import (`.ics` / iCalendar), fully offline.
//!
//! Upcoming meetings come from a calendar *file* the user exports from
//! Outlook, Google Calendar or Apple Calendar — nothing logs in to a cloud
//! calendar. Supports line folding, escaped text, UTC (`Z`), floating and
//! `TZID` times (read as host-local time), all-day events, and the common
//! recurrence rules (DAILY/WEEKLY/MONTHLY with INTERVAL, COUNT, UNTIL, BYDAY)
//! plus EXDATE, expanded over a bounded window.

use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalendarEvent {
    pub uid: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub location: String,
    pub url: String,
    pub organizer: String,
    pub attendees: Vec<String>,
    pub description: String,
}

/// Unfolds RFC 5545 continuation lines (a leading space or tab).
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            if let Some(last) = lines.last_mut() {
                last.push_str(&raw[1..]);
            }
        } else if !raw.is_empty() {
            lines.push(raw.to_string());
        }
    }
    lines
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Splits `NAME;PARAM=x:VALUE` into (name, params, value).
fn split_property(line: &str) -> (String, Vec<(String, String)>, String) {
    let mut in_quotes = false;
    let mut colon = None;
    for (index, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let (head, value) = match colon {
        Some(index) => (&line[..index], &line[index + 1..]),
        None => (line, ""),
    };
    let mut parts = head.split(';');
    let name = parts.next().unwrap_or("").to_ascii_uppercase();
    let params = parts
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            Some((
                key.to_ascii_uppercase(),
                value.trim_matches('"').to_string(),
            ))
        })
        .collect();
    (name, params, value.to_string())
}

fn parse_time(value: &str, params: &[(String, String)]) -> Option<(DateTime<Utc>, bool)> {
    let value = value.trim();
    let all_day = params
        .iter()
        .any(|(k, v)| k == "VALUE" && v.eq_ignore_ascii_case("DATE"))
        || value.len() == 8;
    if all_day {
        let date = NaiveDate::parse_from_str(&value[..8.min(value.len())], "%Y%m%d").ok()?;
        let local = Local
            .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .earliest()?;
        return Some((local.with_timezone(&Utc), true));
    }
    if let Some(stripped) = value.strip_suffix('Z') {
        let naive = NaiveDateTime::parse_from_str(stripped, "%Y%m%dT%H%M%S").ok()?;
        return Some((Utc.from_utc_datetime(&naive), false));
    }
    // Floating or TZID times: read as host-local (calendars are exported in the
    // user's own zone; this avoids shipping a timezone database).
    let naive = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()?;
    let local = Local.from_local_datetime(&naive).earliest()?;
    Some((local.with_timezone(&Utc), false))
}

fn parse_duration(value: &str) -> Option<Duration> {
    // PT1H30M, P1D, PT45M
    let value = value.trim().trim_start_matches('+');
    let rest = value.strip_prefix('P')?;
    let (days_part, time_part) = match rest.split_once('T') {
        Some((d, t)) => (d, t),
        None => (rest, ""),
    };
    let mut total = Duration::zero();
    let mut number = String::new();
    for c in days_part.chars() {
        if c.is_ascii_digit() {
            number.push(c);
        } else {
            let n: i64 = number.parse().ok()?;
            number.clear();
            total += match c {
                'W' => Duration::weeks(n),
                'D' => Duration::days(n),
                _ => return None,
            };
        }
    }
    for c in time_part.chars() {
        if c.is_ascii_digit() {
            number.push(c);
        } else {
            let n: i64 = number.parse().ok()?;
            number.clear();
            total += match c {
                'H' => Duration::hours(n),
                'M' => Duration::minutes(n),
                'S' => Duration::seconds(n),
                _ => return None,
            };
        }
    }
    Some(total)
}

fn person(value: &str, params: &[(String, String)]) -> String {
    if let Some((_, name)) = params.iter().find(|(k, _)| k == "CN") {
        return name.clone();
    }
    value
        .trim_start_matches("mailto:")
        .trim_start_matches("MAILTO:")
        .to_string()
}

fn find_url(text: &str) -> String {
    for word in text.split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"') {
        let lower = word.to_ascii_lowercase();
        let meeting_host = [
            "zoom.us/",
            "teams.microsoft.com/",
            "meet.google.com/",
            "webex.com/",
            "whereby.com/",
            "meet.jit.si/",
        ]
        .iter()
        .any(|host| lower.contains(host));
        if (lower.starts_with("https://") || lower.starts_with("http://")) && meeting_host {
            return word.trim_end_matches(['.', ',', ')', ';']).to_string();
        }
    }
    String::new()
}

#[derive(Default)]
struct Draft {
    uid: String,
    title: String,
    start: Option<(DateTime<Utc>, bool)>,
    end: Option<DateTime<Utc>>,
    duration: Option<Duration>,
    location: String,
    url: String,
    organizer: String,
    attendees: Vec<String>,
    description: String,
    rrule: String,
    exdates: Vec<DateTime<Utc>>,
    recurrence_id: Option<DateTime<Utc>>,
    cancelled: bool,
}

struct Rule {
    freq: String,
    interval: i64,
    count: Option<usize>,
    until: Option<DateTime<Utc>>,
    by_day: Vec<Weekday>,
}

fn parse_rule(value: &str) -> Option<Rule> {
    let mut rule = Rule {
        freq: String::new(),
        interval: 1,
        count: None,
        until: None,
        by_day: Vec::new(),
    };
    for part in value.split(';') {
        let (key, value) = part.split_once('=')?;
        match key.to_ascii_uppercase().as_str() {
            "FREQ" => rule.freq = value.to_ascii_uppercase(),
            "INTERVAL" => rule.interval = value.parse().unwrap_or(1).max(1),
            "COUNT" => rule.count = value.parse().ok(),
            "UNTIL" => rule.until = parse_time(value, &[]).map(|(t, _)| t),
            "BYDAY" => {
                rule.by_day = value
                    .split(',')
                    .filter_map(|day| {
                        match day.trim_start_matches(|c: char| c == '-' || c.is_ascii_digit()) {
                            "MO" => Some(Weekday::Mon),
                            "TU" => Some(Weekday::Tue),
                            "WE" => Some(Weekday::Wed),
                            "TH" => Some(Weekday::Thu),
                            "FR" => Some(Weekday::Fri),
                            "SA" => Some(Weekday::Sat),
                            "SU" => Some(Weekday::Sun),
                            _ => None,
                        }
                    })
                    .collect()
            }
            _ => {}
        }
    }
    if matches!(rule.freq.as_str(), "DAILY" | "WEEKLY" | "MONTHLY") {
        Some(rule)
    } else {
        None
    }
}

/// Occurrence start times of a recurring event, within `[from, to]`.
fn expand(
    start: DateTime<Utc>,
    rule: &Rule,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<DateTime<Utc>> {
    let mut out = Vec::new();
    let mut produced = 0usize;
    let local_start = start.with_timezone(&Local);
    let time = local_start.time();
    let mut cursor = local_start.date_naive();
    let limit = 3660; // ten years of days: hard stop for malformed rules
    for step in 0..limit {
        let candidates: Vec<NaiveDate> = match rule.freq.as_str() {
            "DAILY" => {
                if step as i64 % rule.interval == 0 {
                    vec![cursor]
                } else {
                    vec![]
                }
            }
            "WEEKLY" => {
                let week = (cursor - local_start.date_naive()).num_days().div_euclid(7);
                let days = if rule.by_day.is_empty() {
                    vec![local_start.weekday()]
                } else {
                    rule.by_day.clone()
                };
                if week % rule.interval == 0 && days.contains(&cursor.weekday()) {
                    vec![cursor]
                } else {
                    vec![]
                }
            }
            _ => {
                let months = (cursor.year() - local_start.year()) as i64 * 12
                    + cursor.month() as i64
                    - local_start.month() as i64;
                if cursor.day() == local_start.day() && months % rule.interval == 0 {
                    vec![cursor]
                } else {
                    vec![]
                }
            }
        };
        for date in candidates {
            let Some(local) = Local.from_local_datetime(&date.and_time(time)).earliest() else {
                continue;
            };
            let at = local.with_timezone(&Utc);
            if at < start {
                continue;
            }
            if let Some(until) = rule.until {
                if at > until {
                    return out;
                }
            }
            produced += 1;
            if let Some(count) = rule.count {
                if produced > count {
                    return out;
                }
            }
            if at > to {
                return out;
            }
            if at >= from {
                out.push(at);
            }
        }
        cursor += Duration::days(1);
    }
    out
}

/// Parses an iCalendar document and returns event occurrences overlapping
/// `[from, to]` (recurring events expanded), sorted by start time.
pub fn parse(text: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<CalendarEvent> {
    let mut drafts: Vec<Draft> = Vec::new();
    let mut current: Option<Draft> = None;
    for line in unfold(text) {
        let (name, params, value) = split_property(&line);
        match (name.as_str(), value.to_ascii_uppercase().as_str()) {
            ("BEGIN", "VEVENT") => current = Some(Draft::default()),
            ("END", "VEVENT") => {
                if let Some(draft) = current.take() {
                    drafts.push(draft);
                }
            }
            _ => {
                let Some(draft) = current.as_mut() else {
                    continue;
                };
                match name.as_str() {
                    "UID" => draft.uid = value.trim().to_string(),
                    "SUMMARY" => draft.title = unescape(&value),
                    "DTSTART" => draft.start = parse_time(&value, &params),
                    "DTEND" => draft.end = parse_time(&value, &params).map(|(t, _)| t),
                    "DURATION" => draft.duration = parse_duration(&value),
                    "LOCATION" => draft.location = unescape(&value),
                    "URL" => draft.url = value.trim().to_string(),
                    "DESCRIPTION" => draft.description = unescape(&value),
                    "ORGANIZER" => draft.organizer = person(&value, &params),
                    "ATTENDEE" => draft.attendees.push(person(&value, &params)),
                    "RRULE" => draft.rrule = value.trim().to_string(),
                    "EXDATE" => {
                        for item in value.split(',') {
                            if let Some((t, _)) = parse_time(item, &params) {
                                draft.exdates.push(t);
                            }
                        }
                    }
                    "RECURRENCE-ID" => {
                        draft.recurrence_id = parse_time(&value, &params).map(|(t, _)| t)
                    }
                    "STATUS" => draft.cancelled = value.trim().eq_ignore_ascii_case("CANCELLED"),
                    _ => {}
                }
            }
        }
    }

    // Moved/cancelled single occurrences override the series.
    let overrides: Vec<(String, DateTime<Utc>)> = drafts
        .iter()
        .filter_map(|d| d.recurrence_id.map(|t| (d.uid.clone(), t)))
        .collect();

    let mut events = Vec::new();
    for draft in &drafts {
        let Some((start, all_day)) = draft.start else {
            continue;
        };
        if draft.cancelled {
            continue;
        }
        let length = draft
            .end
            .map(|end| end - start)
            .or(draft.duration)
            .unwrap_or_else(|| {
                if all_day {
                    Duration::days(1)
                } else {
                    Duration::hours(1)
                }
            })
            .max(Duration::minutes(1));
        let starts: Vec<DateTime<Utc>> =
            match (draft.recurrence_id.is_none(), parse_rule(&draft.rrule)) {
                (true, Some(rule)) => expand(start, &rule, from - length, to)
                    .into_iter()
                    .filter(|t| !draft.exdates.contains(t))
                    .filter(|t| {
                        !overrides
                            .iter()
                            .any(|(uid, at)| uid == &draft.uid && at == t)
                    })
                    .collect(),
                _ => vec![start],
            };
        for at in starts {
            let end = at + length;
            if end < from || at > to {
                continue;
            }
            let url = if draft.url.is_empty() {
                let from_location = find_url(&draft.location);
                if from_location.is_empty() {
                    find_url(&draft.description)
                } else {
                    from_location
                }
            } else {
                draft.url.clone()
            };
            events.push(CalendarEvent {
                uid: if draft.uid.is_empty() {
                    format!("{}-{}", draft.title, at.timestamp())
                } else {
                    draft.uid.clone()
                },
                title: if draft.title.trim().is_empty() {
                    "Untitled meeting".into()
                } else {
                    draft.title.trim().to_string()
                },
                starts_at: at,
                ends_at: end,
                location: draft.location.clone(),
                url,
                organizer: draft.organizer.clone(),
                attendees: draft.attendees.clone(),
                description: draft.description.chars().take(4000).collect(),
            });
        }
    }
    events.sort_by_key(|event| event.starts_at);
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:standup-1\r\nSUMMARY:Daily standup\\, security team\r\nDTSTART:20261207T043000Z\r\nDTEND:20261207T044500Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR;COUNT=6\r\nEXDATE:20261209T043000Z\r\nORGANIZER;CN=Priya Shah:mailto:priya@example.com\r\nATTENDEE;CN=Arjun:mailto:arjun@example.com\r\nATTENDEE:mailto:rahil@example.com\r\nDESCRIPTION:Join: https://zoom.us/j/123456789?pwd=abc\\nAgenda: blockers\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:audit\r\nSUMMARY:ISO 27001 audit kickoff\r\nDTSTART:20261210T090000Z\r\nDURATION:PT1H30M\r\nLOCATION:https://teams.microsoft.com/l/meetup-join/abc\r\n DEF\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:cancelled\r\nSUMMARY:Gone\r\nSTATUS:CANCELLED\r\nDTSTART:20261210T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn expands_weekly_rules_with_exdates_and_count() {
        let events = parse(
            SAMPLE,
            at("2026-12-01T00:00:00Z"),
            at("2027-01-31T00:00:00Z"),
        );
        let standups: Vec<_> = events
            .iter()
            .filter(|e| e.uid == "standup-1")
            .map(|e| e.starts_at)
            .collect();
        // COUNT=6 from Mon 7 Dec: 7, 9(excluded), 11, 14, 16, 18.
        assert_eq!(standups.len(), 5);
        assert_eq!(standups[0], at("2026-12-07T04:30:00Z"));
        assert!(!standups.contains(&at("2026-12-09T04:30:00Z")));
        let first = &events[0];
        assert_eq!(first.title, "Daily standup, security team");
        assert_eq!(first.organizer, "Priya Shah");
        assert_eq!(
            first.attendees,
            vec!["Arjun".to_string(), "rahil@example.com".to_string()]
        );
        assert_eq!(first.url, "https://zoom.us/j/123456789?pwd=abc");
        assert_eq!(first.ends_at - first.starts_at, Duration::minutes(15));
    }

    #[test]
    fn durations_folding_links_and_cancellations() {
        let events = parse(
            SAMPLE,
            at("2026-12-10T00:00:00Z"),
            at("2026-12-11T00:00:00Z"),
        );
        let audit = events.iter().find(|e| e.uid == "audit").unwrap();
        assert_eq!(audit.ends_at - audit.starts_at, Duration::minutes(90));
        assert_eq!(
            audit.url,
            "https://teams.microsoft.com/l/meetup-join/abcDEF"
        );
        assert!(events.iter().all(|e| e.uid != "cancelled"));
    }

    #[test]
    fn window_filters_and_garbage_is_ignored() {
        assert!(parse(
            SAMPLE,
            at("2030-01-01T00:00:00Z"),
            at("2030-02-01T00:00:00Z")
        )
        .is_empty());
        assert!(parse(
            "not a calendar",
            at("2026-01-01T00:00:00Z"),
            at("2027-01-01T00:00:00Z")
        )
        .is_empty());
        assert_eq!(parse_duration("P1DT2H"), Some(Duration::hours(26)));
    }
}
