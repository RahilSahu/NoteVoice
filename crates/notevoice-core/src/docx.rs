//! Dependency-free Word (.docx) writer.
//!
//! A .docx is an OPC zip with OOXML parts. Entries are stored (not deflated),
//! which every Word/LibreOffice/Google Docs reader accepts for small documents.
//! No template, no macro, nothing that could execute on the reader's machine.

use crate::export::ExportBundle;

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

const DOC_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"></Relationships>"#;

pub fn render(bundle: &ExportBundle<'_>) -> Vec<u8> {
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{}{}<w:sectPr>\
<w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\"/>\
</w:sectPr></w:body></w:document>",
        body(bundle),
        String::new()
    );

    let files: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", DOC_RELS.as_bytes()),
    ];
    zip_store(files)
}

fn body(bundle: &ExportBundle<'_>) -> String {
    let meeting = bundle.meeting;
    let mut out = String::new();

    out.push_str(&paragraph(&meeting.title, 40, true));
    out.push_str(&paragraph(
        &format!(
            "{}  ·  {}  ·  {}  ·  {}",
            meeting.started_at,
            duration_label(meeting.duration_ms),
            meeting.language,
            meeting.platform
        ),
        18,
        false,
    ));
    if !meeting.participants.is_empty() {
        out.push_str(&paragraph(
            &format!("Participants: {}", meeting.participants.join(", ")),
            18,
            false,
        ));
    }
    out.push_str(&paragraph("", 20, false));

    if let Some(summary) = bundle.summary {
        out.push_str(&paragraph("Summary", 28, true));
        for line in summary.content_md.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let heading = trimmed.starts_with('#');
            let text = trimmed
                .trim_start_matches('#')
                .trim()
                .trim_start_matches(['-', '*', ' ']);
            out.push_str(&paragraph(text, if heading { 24 } else { 20 }, heading));
        }
        if !summary.actions.is_empty() {
            out.push_str(&paragraph("Action items", 28, true));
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
                out.push_str(&paragraph(
                    &format!("• {owner} — {}{due}", action.task),
                    20,
                    false,
                ));
            }
        }
    }

    if !meeting.notes.trim().is_empty() {
        out.push_str(&paragraph("Notes", 28, true));
        for line in meeting.notes.lines() {
            out.push_str(&paragraph(line, 20, false));
        }
    }

    out.push_str(&paragraph("Transcript", 28, true));
    for segment in bundle.segments {
        out.push_str(&paragraph(
            &format!(
                "[{}] {}: {}",
                timecode(segment.start_ms),
                segment.speaker,
                segment.text.trim()
            ),
            20,
            false,
        ));
    }
    out.push_str(&paragraph(
        "Exported from NoteVoice.ai — processed entirely on local infrastructure.",
        16,
        false,
    ));
    out
}

fn paragraph(text: &str, half_points: u32, bold: bool) -> String {
    let run_props = if bold {
        format!("<w:rPr><w:b/><w:sz w:val=\"{half_points}\"/></w:rPr>")
    } else {
        format!("<w:rPr><w:sz w:val=\"{half_points}\"/></w:rPr>")
    };
    format!(
        "<w:p><w:pPr><w:spacing w:after=\"80\"/></w:pPr>\
<w:r>{run_props}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
        escape_xml(text)
    )
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn timecode(ms: i64) -> String {
    let ms = ms.max(0);
    format!(
        "{:02}:{:02}:{:02}",
        ms / 3_600_000,
        (ms % 3_600_000) / 60_000,
        (ms % 60_000) / 1000
    )
}

fn duration_label(ms: i64) -> String {
    format!("{}m {:02}s", ms / 60_000, (ms % 60_000) / 1000)
}

fn zip_store(files: Vec<(&str, &[u8])>) -> Vec<u8> {
    let count = files.len() as u16;
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();

    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        let name_bytes = name.as_bytes();

        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra length
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&20u16.to_le_bytes()); // needed
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let directory_offset = out.len() as u32;
    let directory_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&directory_size.to_le_bytes());
    out.extend_from_slice(&directory_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Meeting, Segment};

    #[test]
    fn crc32_matches_known_value() {
        assert_eq!(crc32(b"hello"), 0x3610_A686);
    }

    #[test]
    fn zip_has_end_of_directory() {
        let bytes = zip_store(vec![("a.txt", b"hello")]);
        assert_eq!(&bytes[0..4], b"PK\x03\x04");
        let eocd = b"PK\x05\x06";
        assert!(bytes.windows(4).any(|window| window == eocd));
    }

    #[test]
    fn document_contains_transcript_and_is_well_formed_enough() {
        let meeting = Meeting {
            id: "m".into(),
            title: "Board <review> & planning".into(),
            platform: "notevoice".into(),
            status: "completed".into(),
            language: "en".into(),
            started_at: "2026-02-01T09:00:00Z".into(),
            ended_at: None,
            participants: vec![],
            notes: "Keep <this> safe".into(),
            duration_ms: 90_000,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let segments = vec![Segment {
            id: "s1".into(),
            meeting_id: "m".into(),
            start_ms: 0,
            end_ms: 2000,
            speaker: "Ada".into(),
            text: "We ship on Friday.".into(),
            confidence: 1.0,
            source: "live".into(),
            created_at: String::new(),
        }];
        let export = ExportBundle {
            meeting: &meeting,
            segments: &segments,
            speakers: &[],
            summary: None,
        };
        let xml = body(&export);
        assert!(xml.contains("We ship on Friday."));
        assert!(xml.contains("Board &lt;review&gt; &amp; planning"));
        assert!(xml.contains("Keep &lt;this&gt; safe"));
        assert!(xml.contains("<w:p>"));
    }
}
