//! Markdown → speakable text for agent speech.
//!
//! Agents (MCP, the OpenAI-compatible API) usually send chat-style Markdown.
//! Read aloud verbatim it becomes "asterisk asterisk important asterisk
//! asterisk" and full URLs. This keeps the words and drops the markup.
//! Paralinguistic tags such as `[laugh]` survive untouched.

use std::sync::OnceLock;

use regex::Regex;

struct Rules {
    fence: Regex,
    image: Regex,
    link: Regex,
    url: Regex,
    html: Regex,
    heading: Regex,
    bullet: Regex,
    quote: Regex,
    rule: Regex,
    table_sep: Regex,
    strong: Regex,
    emphasis: Regex,
    underscore: Regex,
    strike: Regex,
    code: Regex,
    spaces: Regex,
    blank: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| Rules {
        fence: Regex::new(r"(?s)```.*?(```|\z)").unwrap(),
        image: Regex::new(r"!\[([^\]]*)\]\([^)]*\)").unwrap(),
        link: Regex::new(r"\[([^\]]+)\]\((?:[^)(]|\([^)]*\))*\)").unwrap(),
        url: Regex::new(r"<?https?://([A-Za-z0-9.-]+)[^\s>)]*>?").unwrap(),
        html: Regex::new(r"</?[A-Za-z][A-Za-z0-9-]*(?:\s[^<>]*)?/?>").unwrap(),
        heading: Regex::new(r"(?m)^\s{0,3}#{1,6}\s+(.*?)\s*#*\s*$").unwrap(),
        bullet: Regex::new(r"(?m)^\s*(?:[-*+]|\d{1,3}[.)])\s+(?:\[[ xX]\]\s+)?").unwrap(),
        quote: Regex::new(r"(?m)^\s{0,3}>\s?").unwrap(),
        rule: Regex::new(r"(?m)^\s{0,3}(?:[-*_]\s*){3,}$").unwrap(),
        table_sep: Regex::new(
            r"(?m)^[ \t]*\|?[ \t]*:?-{2,}:?[ \t]*(?:\|[ \t]*:?-{2,}:?[ \t]*)*\|?[ \t]*(?:\n|$)",
        )
        .unwrap(),
        strong: Regex::new(r"\*\*(.+?)\*\*|__(.+?)__").unwrap(),
        emphasis: Regex::new(r"\*([^*\s][^*]*?)\*").unwrap(),
        underscore: Regex::new(r"(^|[^\w])_([^_\s][^_]*?)_($|[^\w])").unwrap(),
        strike: Regex::new(r"~~(.+?)~~").unwrap(),
        code: Regex::new(r"`([^`]+)`").unwrap(),
        spaces: Regex::new(r"[ \t]{2,}").unwrap(),
        blank: Regex::new(r"\n{3,}").unwrap(),
    })
}

/// Whether `text` looks like Markdown worth converting.
pub fn looks_like_markdown(text: &str) -> bool {
    let r = rules();
    text.contains("```")
        || text.contains("**")
        || text.contains('`')
        || r.link.is_match(text)
        || r.heading.is_match(text)
        || r.url.is_match(text)
        || r.bullet.is_match(text) && text.lines().count() > 1
        || text
            .lines()
            .filter(|l| l.trim_start().starts_with('|'))
            .count()
            >= 2
}

/// Converts Markdown to text that reads well aloud.
pub fn speakable(text: &str) -> String {
    if !looks_like_markdown(text) {
        return text.to_string();
    }
    let r = rules();
    let mut out = r.fence.replace_all(text, "(code omitted)").into_owned();
    out = r.image.replace_all(&out, "$1").into_owned();
    out = r.link.replace_all(&out, "$1").into_owned();
    out = r.url.replace_all(&out, "a link to $1").into_owned();
    out = r.html.replace_all(&out, "").into_owned();
    out = r.table_sep.replace_all(&out, "").into_owned();
    out = r.rule.replace_all(&out, "").into_owned();
    out = r.heading.replace_all(&out, "$1.").into_owned();
    out = r.quote.replace_all(&out, "").into_owned();
    out = r.bullet.replace_all(&out, "").into_owned();
    out = r.strong.replace_all(&out, "$1$2").into_owned();
    out = r.strike.replace_all(&out, "$1").into_owned();
    out = r.emphasis.replace_all(&out, "$1").into_owned();
    out = r.underscore.replace_all(&out, "$1$2$3").into_owned();
    out = r.code.replace_all(&out, "$1").into_owned();
    // Table rows: cells become a comma-separated sentence.
    out = out
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('|') && trimmed.ends_with('|') && trimmed.len() > 1 {
                let cells: Vec<&str> = trimmed[1..trimmed.len() - 1]
                    .split('|')
                    .map(str::trim)
                    .filter(|cell| !cell.is_empty())
                    .collect();
                format!("{}.", cells.join(", "))
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    out = r.spaces.replace_all(&out, " ").into_owned();
    out = r.blank.replace_all(&out, "\n\n").into_owned();
    // A heading that already ended in punctuation gets no extra full stop.
    out = out
        .replace("?.", "?")
        .replace("!.", "!")
        .replace("..", ".")
        .replace(":.", ":");
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_and_tags_pass_through() {
        let plain = "Hello there [laugh], this is fine. snake_case stays.";
        assert_eq!(speakable(plain), plain);
    }

    #[test]
    fn markdown_reads_as_words() {
        let md = "# Release notes\n\n**Important:** read the [upgrade guide](https://notevoice.ai/docs/upgrade) first.\n\n- Fixed `retry` logic\n- Added *offline* mode [sigh]\n\n```bash\nmake test\n```\n\nSee https://github.com/example/repo/issues/1 for details.";
        let spoken = speakable(md);
        assert!(spoken.starts_with("Release notes."), "{spoken}");
        assert!(
            spoken.contains("Important: read the upgrade guide first."),
            "{spoken}"
        );
        assert!(spoken.contains("Fixed retry logic"), "{spoken}");
        assert!(spoken.contains("Added offline mode [sigh]"), "{spoken}");
        assert!(spoken.contains("(code omitted)"), "{spoken}");
        assert!(spoken.contains("a link to github.com"), "{spoken}");
        for junk in ["**", "`", "](", "#", "https://"] {
            assert!(!spoken.contains(junk), "{junk} left in {spoken}");
        }
    }

    #[test]
    fn tables_become_sentences() {
        let md = "| Name | Status |\n| --- | --- |\n| API | ready |";
        assert_eq!(speakable(md), "Name, Status.\nAPI, ready.");
    }
}
