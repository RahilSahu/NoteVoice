//! SRT / WebVTT / plain-text rendering for any list of timed cues.

use crate::models::TimedText;

fn stamp(ms: i64, comma: bool) -> String {
    let ms = ms.max(0);
    let (h, m, s, f) = (
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000,
    );
    if comma {
        format!("{h:02}:{m:02}:{s:02},{f:03}")
    } else {
        format!("{h:02}:{m:02}:{s:02}.{f:03}")
    }
}

fn end_of(cue: &TimedText) -> i64 {
    if cue.end_ms > cue.start_ms {
        cue.end_ms
    } else {
        cue.start_ms + 1500
    }
}

/// Splits one long transcript into a single cue spanning the clip (pre-0.3 captures).
pub fn whole_clip(text: &str, duration_ms: i64) -> Vec<TimedText> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    vec![TimedText {
        start_ms: 0,
        end_ms: duration_ms.max(1000),
        text: text.trim().to_string(),
    }]
}

pub fn to_srt(cues: &[TimedText]) -> String {
    let mut out = String::new();
    for (index, cue) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            index + 1,
            stamp(cue.start_ms, true),
            stamp(end_of(cue), true),
            cue.text.trim()
        ));
    }
    out
}

pub fn to_vtt(cues: &[TimedText]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        let text = cue
            .text
            .trim()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            stamp(cue.start_ms, false),
            stamp(end_of(cue), false),
            text
        ));
    }
    out
}

pub fn to_txt(cues: &[TimedText]) -> String {
    cues.iter()
        .map(|cue| cue.text.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues() -> Vec<TimedText> {
        vec![
            TimedText {
                start_ms: 0,
                end_ms: 1250,
                text: "Hello there.".into(),
            },
            TimedText {
                start_ms: 3_723_456,
                end_ms: 0,
                text: "a <b> & c".into(),
            },
        ]
    }

    #[test]
    fn srt_numbering_and_commas() {
        let srt = to_srt(&cues());
        assert!(srt.starts_with(
            "1\n00:00:00,000 --> 00:00:01,250\nHello there.\n\n2\n01:02:03,456 --> 01:02:04,956"
        ));
    }

    #[test]
    fn vtt_header_dots_and_escaping() {
        let vtt = to_vtt(&cues());
        assert!(vtt.starts_with("WEBVTT\n\n00:00:00.000 --> 00:00:01.250\n"));
        assert!(vtt.contains("a &lt;b&gt; &amp; c"));
    }

    #[test]
    fn whole_clip_fallback() {
        assert_eq!(whole_clip("  ", 1000).len(), 0);
        assert_eq!(whole_clip("hi", 400)[0].end_ms, 1000);
    }
}
