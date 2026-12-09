//! Export formats. Meetings leave the system in open formats only: Markdown,
//! plain text, SRT, WebVTT, JSON and a self-contained HTML page.

use anyhow::{bail, Result};

use crate::models::{Meeting, Segment, Speaker, Summary};

pub struct ExportBundle<'a> {
    pub meeting: &'a Meeting,
    pub segments: &'a [Segment],
    pub speakers: &'a [Speaker],
    pub summary: Option<&'a Summary>,
}

pub fn supported() -> &'static [&'static str] {
    &["md", "txt", "srt", "vtt", "json", "html", "pdf", "docx"]
}

/// Renders a meeting. Text formats return their UTF-8 bytes; PDF and DOCX
/// return real binary documents, so callers must not assume `String`.
pub fn render(bundle: &ExportBundle<'_>, format: &str) -> Result<(Vec<u8>, String)> {
    let format = format.trim().to_ascii_lowercase();
    let ext = match format.as_str() {
        "markdown" => "md".to_string(),
        other => other.to_string(),
    };
    if format == "pdf" {
        return Ok((crate::pdf::render(bundle), ext));
    }
    if format == "docx" {
        return Ok((crate::docx::render(bundle), ext));
    }
    let body = match format.as_str() {
        "md" | "markdown" => markdown(bundle),
        "txt" | "text" => plain(bundle),
        "srt" => srt(bundle),
        "vtt" => vtt(bundle),
        "json" => serde_json::to_string_pretty(&serde_json::json!({
            "meeting": bundle.meeting,
            "speakers": bundle.speakers,
            "segments": bundle.segments,
            "summary": bundle.summary,
        }))?,
        "html" => html(bundle),
        other => bail!("unsupported export format: {other}"),
    };
    Ok((body.into_bytes(), ext))
}

fn timecode(ms: i64, comma: bool) -> String {
    let ms = ms.max(0);
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    let millis = ms % 1000;
    let sep = if comma { ',' } else { '.' };
    format!("{hours:02}:{minutes:02}:{seconds:02}{sep}{millis:03}")
}

fn duration_label(ms: i64) -> String {
    let minutes = ms / 60_000;
    let seconds = (ms % 60_000) / 1000;
    format!("{minutes}m {seconds:02}s")
}

fn markdown(bundle: &ExportBundle<'_>) -> String {
    let m = bundle.meeting;
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", m.title));
    out.push_str(&format!(
        "- **Date:** {}\n- **Duration:** {}\n- **Language:** {}\n- **Platform:** {}\n- **Status:** {}\n",
        m.started_at,
        duration_label(m.duration_ms),
        m.language,
        m.platform,
        m.status
    ));
    if !m.participants.is_empty() {
        out.push_str(&format!(
            "- **Participants:** {}\n",
            m.participants.join(", ")
        ));
    }
    out.push('\n');

    if let Some(summary) = bundle.summary {
        out.push_str("## Summary\n\n");
        out.push_str(summary.content_md.trim());
        out.push_str("\n\n");
        if !summary.actions.is_empty() {
            out.push_str("## Action items\n\n");
            for item in &summary.actions {
                let owner = if item.owner.is_empty() {
                    "Unassigned"
                } else {
                    &item.owner
                };
                let due = if item.due.is_empty() {
                    String::new()
                } else {
                    format!(" _(due {})_", item.due)
                };
                out.push_str(&format!("- [ ] **{}** — {}{}\n", owner, item.task, due));
            }
            out.push('\n');
        }
    }

    if !m.notes.trim().is_empty() {
        out.push_str("## Notes\n\n");
        out.push_str(m.notes.trim());
        out.push_str("\n\n");
    }

    out.push_str("## Transcript\n\n");
    for segment in bundle.segments {
        out.push_str(&format!(
            "**[{}] {}** ({})\n\n{}\n\n",
            timecode(segment.start_ms, false),
            segment.speaker,
            timecode(segment.end_ms, false),
            segment.text.trim()
        ));
    }
    out.push_str(
        "---\n\n_Exported from NoteVoice.ai — processed entirely on local infrastructure._\n",
    );
    out
}

fn plain(bundle: &ExportBundle<'_>) -> String {
    let m = bundle.meeting;
    let mut out = String::new();
    out.push_str(&format!("{}\n{}\n\n", m.title, "=".repeat(m.title.len())));
    out.push_str(&format!(
        "Date: {}\nDuration: {}\nLanguage: {}\n\n",
        m.started_at,
        duration_label(m.duration_ms),
        m.language
    ));
    if let Some(summary) = bundle.summary {
        out.push_str("SUMMARY\n-------\n");
        out.push_str(summary.content_md.trim());
        out.push_str("\n\n");
    }
    out.push_str("TRANSCRIPT\n----------\n");
    for segment in bundle.segments {
        out.push_str(&format!(
            "[{}] {}: {}\n",
            timecode(segment.start_ms, false),
            segment.speaker,
            segment.text.trim()
        ));
    }
    out
}

fn srt(bundle: &ExportBundle<'_>) -> String {
    let mut out = String::new();
    for (i, segment) in bundle.segments.iter().enumerate() {
        let end = if segment.end_ms > segment.start_ms {
            segment.end_ms
        } else {
            segment.start_ms + 1500
        };
        out.push_str(&format!(
            "{}\n{} --> {}\n{}: {}\n\n",
            i + 1,
            timecode(segment.start_ms, true),
            timecode(end, true),
            segment.speaker,
            segment.text.trim()
        ));
    }
    out
}

fn vtt(bundle: &ExportBundle<'_>) -> String {
    let mut out = String::from("WEBVTT\n\n");
    out.push_str(&format!("NOTE {}\n\n", bundle.meeting.title));
    for segment in bundle.segments {
        let end = if segment.end_ms > segment.start_ms {
            segment.end_ms
        } else {
            segment.start_ms + 1500
        };
        out.push_str(&format!(
            "{} --> {}\n<v {}>{}\n\n",
            timecode(segment.start_ms, false),
            timecode(end, false),
            segment.speaker,
            html_escape(segment.text.trim())
        ));
    }
    out
}

fn html(bundle: &ExportBundle<'_>) -> String {
    let m = bundle.meeting;
    let mut rows = String::new();
    for segment in bundle.segments {
        rows.push_str(&format!(
            "<div class=\"seg\"><span class=\"t\">{}</span><span class=\"s\">{}</span><p>{}</p></div>\n",
            timecode(segment.start_ms, false),
            html_escape(&segment.speaker),
            html_escape(segment.text.trim())
        ));
    }
    let summary_html = bundle
        .summary
        .map(|s| {
            let mut actions = String::new();
            if !s.actions.is_empty() {
                actions.push_str("<h3>Action items</h3><ul>");
                for a in &s.actions {
                    actions.push_str(&format!(
                        "<li><strong>{}</strong> — {}</li>",
                        html_escape(&a.owner),
                        html_escape(&a.task)
                    ));
                }
                actions.push_str("</ul>");
            }
            format!(
                "<section><h2>Summary</h2>{}{}</section>",
                markdown_paragraphs(&s.content_md),
                actions
            )
        })
        .unwrap_or_default();

    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
<title>{title}</title><style>body{{font:16px/1.6 system-ui,sans-serif;max-width:820px;margin:40px auto;padding:0 20px;color:#16161d}}\
h1{{margin-bottom:4px}}.meta{{color:#666;font-size:14px}}.seg{{border-top:1px solid #eee;padding:10px 0}}\
.t{{color:#888;font-variant-numeric:tabular-nums;margin-right:10px}}.s{{font-weight:600;margin-right:10px}}\
p{{margin:4px 0}}section{{background:#f7f7fb;border-radius:10px;padding:16px 20px;margin:20px 0}}</style></head>\
<body><h1>{title}</h1><div class=\"meta\">{date} · {duration} · {lang} · {platform}</div>\
{summary}<h2>Transcript</h2>{rows}<footer class=\"meta\">Exported from NoteVoice.ai (local processing)</footer></body></html>",
        lang = html_escape(&m.language),
        title = html_escape(&m.title),
        date = html_escape(&m.started_at),
        duration = duration_label(m.duration_ms),
        platform = html_escape(&m.platform),
        summary = summary_html,
        rows = rows
    )
}

fn markdown_paragraphs(md: &str) -> String {
    md.split("\n\n")
        .map(|p| format!("<p>{}</p>", html_escape(p.replace("**", "").trim())))
        .collect::<Vec<_>>()
        .join("")
}

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Meeting, Segment};

    fn fixture() -> (Meeting, Vec<Segment>) {
        let meeting = Meeting {
            id: "m1".into(),
            title: "Weekly sync".into(),
            platform: "notevoice".into(),
            status: "completed".into(),
            language: "en".into(),
            started_at: "2026-01-01T10:00:00Z".into(),
            ended_at: Some("2026-01-01T10:30:00Z".into()),
            participants: vec!["Ada".into()],
            notes: String::new(),
            duration_ms: 1_800_000,
            created_at: "2026-01-01T10:00:00Z".into(),
            updated_at: "2026-01-01T10:30:00Z".into(),
        };
        let segments = vec![
            Segment {
                id: "s1".into(),
                meeting_id: "m1".into(),
                start_ms: 0,
                end_ms: 2500,
                speaker: "Ada".into(),
                text: "We ship on Friday.".into(),
                confidence: 0.9,
                source: "live".into(),
                created_at: "2026-01-01T10:00:01Z".into(),
            },
            Segment {
                id: "s2".into(),
                meeting_id: "m1".into(),
                start_ms: 61_000,
                end_ms: 63_250,
                speaker: "Grace".into(),
                text: "Budget is approved <today>.".into(),
                confidence: 0.8,
                source: "live".into(),
                created_at: "2026-01-01T10:01:01Z".into(),
            },
        ];
        (meeting, segments)
    }

    fn text(bundle: &ExportBundle<'_>, format: &str) -> String {
        let (bytes, _) = render(bundle, format).expect("format renders");
        String::from_utf8(bytes).expect("utf-8")
    }

    #[test]
    fn renders_all_formats() {
        let (meeting, segments) = fixture();
        let bundle = ExportBundle {
            meeting: &meeting,
            segments: &segments,
            speakers: &[],
            summary: None,
        };
        for format in supported() {
            let (body, ext) = render(&bundle, format).expect("format renders");
            assert!(!body.is_empty(), "{format} output empty");
            assert!(!ext.is_empty());
        }
    }

    #[test]
    fn srt_uses_comma_timecodes() {
        let (meeting, segments) = fixture();
        let bundle = ExportBundle {
            meeting: &meeting,
            segments: &segments,
            speakers: &[],
            summary: None,
        };
        let srt = text(&bundle, "srt");
        assert!(srt.contains("00:00:00,000 --> 00:00:02,500"), "got: {srt}");
        assert!(srt.contains("2\n00:01:01,000 --> 00:01:03,250"));
    }

    #[test]
    fn html_escapes_transcript() {
        let (meeting, segments) = fixture();
        let bundle = ExportBundle {
            meeting: &meeting,
            segments: &segments,
            speakers: &[],
            summary: None,
        };
        let html = text(&bundle, "html");
        assert!(html.contains("&lt;today&gt;"));
        assert!(!html.contains("<today>"));
    }

    #[test]
    fn pdf_and_docx_are_real_documents() {
        let (meeting, segments) = fixture();
        let bundle = ExportBundle {
            meeting: &meeting,
            segments: &segments,
            speakers: &[],
            summary: None,
        };
        let (pdf, ext) = render(&bundle, "pdf").unwrap();
        assert_eq!(ext, "pdf");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Type /Catalog"));
        assert!(text.contains("startxref"));

        let (docx, ext) = render(&bundle, "docx").unwrap();
        assert_eq!(ext, "docx");
        assert_eq!(&docx[0..4], b"PK\x03\x04");
        let name = b"word/document.xml";
        assert!(docx.windows(name.len()).any(|window| window == name));
    }

    #[test]
    fn rejects_unknown_format() {
        let (meeting, segments) = fixture();
        let bundle = ExportBundle {
            meeting: &meeting,
            segments: &segments,
            speakers: &[],
            summary: None,
        };
        assert!(render(&bundle, "xlsx").is_err());
    }
}
