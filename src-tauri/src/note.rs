use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

const VALID_COLORS: [&str; 7] = [
    "yellow", "green", "pink", "purple", "blue", "gray", "charcoal",
];

/// A sticky note: YAML front-matter fields plus the free-form body that follows.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Note {
    pub id: String,
    pub created: String,
    pub updated: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_app: Option<String>,
    #[serde(
        deserialize_with = "deserialize_color",
        skip_serializing_if = "Option::is_none"
    )]
    pub color: Option<String>,
    pub pinned: bool,
    pub secret: bool,
    /// Note body, stored after the front matter rather than in the YAML.
    #[serde(skip)]
    pub body: String,
}

/// Accepts only the palette colors; any other value degrades to `None`.
fn deserialize_color<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_yaml_ng::Value>::deserialize(deserializer)?;
    Ok(value
        .as_ref()
        .and_then(serde_yaml_ng::Value::as_str)
        .map(str::to_owned)
        .filter(|color| VALID_COLORS.contains(&color.as_str())))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteParseError;

impl fmt::Display for NoteParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid note front matter")
    }
}

impl std::error::Error for NoteParseError {}

/// Parses a note file whose front matter is delimited by the first two `---` lines.
pub fn parse(raw: &str) -> Result<Note, NoteParseError> {
    let normalized = raw.replace("\r\n", "\n");

    let mut lines = normalized.split('\n');
    if lines.next() != Some("---") {
        return Err(NoteParseError);
    }

    let rest: Vec<&str> = lines.collect();
    let close = rest
        .iter()
        .position(|line| *line == "---")
        .ok_or(NoteParseError)?;

    let yaml = rest[..close].join("\n");
    let mut body_lines = &rest[close + 1..];
    // `serialize` inserts a single blank line between the closing `---` and the body.
    if body_lines.first() == Some(&"") {
        body_lines = &body_lines[1..];
    }
    let joined = body_lines.join("\n");
    // Drop only the file's terminal newline; preserve any other trailing whitespace.
    let body = joined.strip_suffix('\n').unwrap_or(&joined).to_owned();

    let mut note: Note = serde_yaml_ng::from_str(&yaml).map_err(|_| NoteParseError)?;
    note.body = body;
    Ok(note)
}

/// Renders a note as `---\n<yaml>---\n\n<body>`.
pub fn serialize(note: &Note) -> String {
    let yaml = serde_yaml_ng::to_string(note).expect("note serialization is infallible");
    format!("---\n{}---\n\n{}", yaml, note.body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_body_starting_with_delimiters() {
        let n = Note { id: "01J".into(), created: "2026-12-10T14:03:22+08:00".into(),
            updated: "2026-12-10T14:03:22+08:00".into(), source_url: Some("https://x.com/a".into()),
            source_title: Some("示例 — 页面".into()), source_app: None, color: Some("purple".into()),
            pinned: false, secret: false, body: "---\nghp_abc\n中文 🎉".into() };
        let back = parse(&serialize(&n)).unwrap();
        assert_eq!(back, n);
    }

    #[test]
    fn crlf_and_missing_optional_fields() {
        let raw = "---\r\nid: 01J\r\ncreated: t\r\nupdated: t\r\n---\r\n\r\nhello\r\n";
        let n = parse(raw).unwrap();
        assert_eq!(n.body, "hello");
        assert_eq!(n.color, None);
    }

    #[test]
    fn unknown_color_and_missing_frontmatter() {
        let raw = "---\nid: 01J\ncreated: t\nupdated: t\ncolor: neon\n---\n\nx";
        assert_eq!(parse(raw).unwrap().color, None);
        assert!(parse("no front matter").is_err());
    }

    #[test]
    fn body_with_trailing_spaces_roundtrips_losslessly() {
        let n = Note { body: "line  ".into(), ..Default::default() };
        let back = parse(&serialize(&n)).unwrap();
        assert_eq!(back.body, "line  ");
        assert_eq!(back, n);
    }
}
