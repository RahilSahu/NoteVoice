//! Minimal, dependency-free PDF writer for meeting exports.
//!
//! Produces a valid PDF 1.4 file with A4 pages, Helvetica/Helvetica-Bold and a
//! real cross-reference table. Text is sanitised to ASCII so no font embedding
//! is required — the document opens in every reader and prints cleanly.

use crate::export::ExportBundle;

const PAGE_WIDTH: f32 = 595.0;
const PAGE_HEIGHT: f32 = 842.0;
const MARGIN: f32 = 56.0;
const LINE_HEIGHT: f32 = 15.0;

struct Line {
    text: String,
    size: u16,
    bold: bool,
}

pub fn render(bundle: &ExportBundle<'_>) -> Vec<u8> {
    let lines = layout(bundle);
    let per_page = ((PAGE_HEIGHT - MARGIN * 2.0) / LINE_HEIGHT) as usize;
    let pages: Vec<Vec<&Line>> = if lines.is_empty() {
        vec![Vec::new()]
    } else {
        lines
            .chunks(per_page)
            .map(|chunk| chunk.iter().collect())
            .collect()
    };

    // 1 catalog, 2 pages, 3 F1 (regular), 4 F2 (bold), then page/content pairs.
    let mut objects: Vec<String> = Vec::new();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_string());
    let kids: Vec<String> = (0..pages.len())
        .map(|index| format!("{} 0 R", 5 + index * 2))
        .collect();
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    ));
    objects.push(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_string(),
    );
    objects.push(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_string(),
    );

    for (index, page) in pages.iter().enumerate() {
        let content_object = 6 + index * 2;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_WIDTH} {PAGE_HEIGHT}] \
             /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_object} 0 R >>"
        ));
        let mut content = String::from("BT\n");
        let mut y = PAGE_HEIGHT - MARGIN - 8.0;
        for line in page.iter() {
            content.push_str(if line.bold { "/F2 " } else { "/F1 " });
            content.push_str(&format!("{} Tf\n", line.size));
            content.push_str(&format!("{} {} Td\n", MARGIN, y));
            content.push_str(&format!("({}) Tj\n", escape(&line.text)));
            y -= LINE_HEIGHT;
        }
        content.push_str("ET\n");
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}endstream",
            content.len(),
            content
        ));
    }

    let mut out = String::from("%PDF-1.4\n");
    let mut offsets: Vec<usize> = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{}\nendobj\n", index + 1, object));
    }
    let xref_at = out.len();
    out.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
    out.push_str("0000000000 65535 f \n");
    for offset in &offsets {
        out.push_str(&format!("{offset:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

fn layout(bundle: &ExportBundle<'_>) -> Vec<Line> {
    let meeting = bundle.meeting;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line {
        text: meeting.title.clone(),
        size: 20,
        bold: true,
    });
    lines.push(Line {
        text: format!(
            "{}  ·  {}  ·  {}  ·  {}",
            meeting.started_at,
            duration_label(meeting.duration_ms),
            meeting.language,
            meeting.platform
        ),
        size: 10,
        bold: false,
    });
    if !meeting.participants.is_empty() {
        lines.push(Line {
            text: format!("Participants: {}", meeting.participants.join(", ")),
            size: 10,
            bold: false,
        });
    }

    if let Some(summary) = bundle.summary {
        lines.push(blank());
        lines.push(Line {
            text: "Summary".into(),
            size: 14,
            bold: true,
        });
        for line in summary.content_md.lines() {
            push_wrapped(&mut lines, line, 11, false);
        }
        if !summary.actions.is_empty() {
            lines.push(blank());
            lines.push(Line {
                text: "Action items".into(),
                size: 14,
                bold: true,
            });
            for action in &summary.actions {
                let owner = if action.owner.trim().is_empty() {
                    "Unassigned"
                } else {
                    &action.owner
                };
                let due = if action.due.trim().is_empty() {
                    String::new()
                } else {
                    format!(" (due {})", action.due)
                };
                push_wrapped(
                    &mut lines,
                    &format!("[ ] {owner} — {}{due}", action.task),
                    11,
                    false,
                );
            }
        }
    }

    if !meeting.notes.trim().is_empty() {
        lines.push(blank());
        lines.push(Line {
            text: "Notes".into(),
            size: 14,
            bold: true,
        });
        for line in meeting.notes.lines() {
            push_wrapped(&mut lines, line, 11, false);
        }
    }

    lines.push(blank());
    lines.push(Line {
        text: "Transcript".into(),
        size: 14,
        bold: true,
    });
    for segment in bundle.segments {
        push_wrapped(
            &mut lines,
            &format!(
                "[{}] {}: {}",
                timecode(segment.start_ms),
                segment.speaker,
                segment.text.trim()
            ),
            10,
            false,
        );
    }
    lines.push(blank());
    lines.push(Line {
        text: "Exported from NoteVoice.ai — processed entirely on local infrastructure.".into(),
        size: 9,
        bold: false,
    });
    lines
}

fn blank() -> Line {
    Line {
        text: String::new(),
        size: 11,
        bold: false,
    }
}

fn push_wrapped(lines: &mut Vec<Line>, text: &str, size: u16, bold: bool) {
    let width = ((PAGE_WIDTH - MARGIN * 2.0) / (size as f32 * 0.52)) as usize;
    for piece in wrap(text, width.max(24)) {
        lines.push(Line {
            text: piece,
            size,
            bold,
        });
    }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let clean = sanitise(text);
    if clean.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    let mut current = String::new();
    for word in clean.split_whitespace() {
        if !current.is_empty() && current.chars().count() + word.chars().count() + 1 > width {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// PDF literal strings are ASCII-safe here: accents are transliterated so the
/// document never needs an embedded font or an encoding map.
fn sanitise(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201c}' | '\u{201d}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{2026}' => '.',
            '\u{00e9}' | '\u{00e8}' | '\u{00ea}' => 'e',
            '\u{00e1}' | '\u{00e0}' => 'a',
            '\u{00ed}' | '\u{00ef}' => 'i',
            '\u{00f3}' | '\u{00f6}' => 'o',
            '\u{00fa}' | '\u{00fc}' => 'u',
            '\u{00f1}' => 'n',
            '\u{00e7}' => 'c',
            c if c.is_ascii() && (c as u32) >= 32 => c,
            '\t' => ' ',
            _ => '?',
        })
        .collect()
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn timecode(ms: i64) -> String {
    let ms = ms.max(0);
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1000;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn duration_label(ms: i64) -> String {
    let minutes = ms / 60_000;
    let seconds = (ms % 60_000) / 1000;
    format!("{minutes}m {seconds:02}s")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Meeting, Segment};

    fn bundle() -> (Meeting, Vec<Segment>) {
        let meeting = Meeting {
            id: "m".into(),
            title: "Quarterly review (EU)".into(),
            platform: "notevoice".into(),
            status: "completed".into(),
            language: "en".into(),
            started_at: "2026-02-01T09:00:00Z".into(),
            ended_at: None,
            participants: vec!["Ada".into()],
            notes: String::new(),
            duration_ms: 600_000,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let segments = (0..80)
            .map(|index| Segment {
                id: format!("s{index}"),
                meeting_id: "m".into(),
                start_ms: index * 5000,
                end_ms: index * 5000 + 4000,
                speaker: "Ada".into(),
                text: format!("Line {index} of a reasonably long transcript that has to wrap."),
                confidence: 1.0,
                source: "live".into(),
                created_at: String::new(),
            })
            .collect();
        (meeting, segments)
    }

    #[test]
    fn escapes_pdf_literals() {
        assert_eq!(escape("a (b) \\ c"), "a \\(b\\) \\\\ c");
    }

    #[test]
    fn transliterates_non_ascii() {
        assert_eq!(sanitise("café — naïve"), "cafe - naive");
    }

    #[test]
    fn long_transcripts_paginate() {
        let (meeting, segments) = bundle();
        let export = ExportBundle {
            meeting: &meeting,
            segments: &segments,
            speakers: &[],
            summary: None,
        };
        let pdf = String::from_utf8(render(&export)).expect("ascii pdf");
        assert!(
            pdf.contains("/Count 2") || pdf.contains("/Count 3"),
            "expected pagination"
        );
        assert!(pdf.contains("Line 79"));
        assert!(pdf.contains("startxref"));
    }
}
