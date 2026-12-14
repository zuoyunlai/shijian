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
    /// A category the user chose explicitly, overriding the local classifier.
    /// One of `secret`, `link`, `note`; absent means "whatever the body looks
    /// like". Encryption still forces `secret`, because the body is unreadable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_override: Option<String>,
    /// User-marked excerpt from another source; shown as a badge and filterable.
    #[serde(default, skip_serializing_if = "is_false")]
    pub excerpt: bool,
    /// The user chose "keep anyway" for a duplicate-content prompt. Persisted
    /// so the same pair does not ask again after a restart.
    #[serde(default, skip_serializing_if = "is_false")]
    pub duplicate_ack: bool,
    /// Whether the body is encrypted with the vault key.
    #[serde(default, skip_serializing_if = "is_false")]
    pub encrypted: bool,
    /// AEAD parameters for an encrypted body; absent on plain notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crypto: Option<NoteCrypto>,
    /// A stable identity for notes that came from an import.
    ///
    /// The key is derived from the source's own timestamp and content, so a
    /// repeated import recognises the note again — even after it was
    /// encrypted (the body on disk is then ciphertext) and even on a machine
    /// in a different time zone (the key never uses a local timestamp).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_key: Option<String>,
    /// Note body, stored after the front matter rather than in the YAML.
    #[serde(skip)]
    pub body: String,
}

/// AEAD parameters recorded in an encrypted note's front matter.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteCrypto {
    pub alg: String,
    pub nonce: String,
    /// AAD domain version. Absent (`None`) means legacy v1 (`note.id`);
    /// `Some(2)` binds `note:v2:{id}` so cross-domain ciphertexts such as
    /// `ai.json.enc` (`AAD = b"ai-config"`) can never be decrypted as a note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aad_version: Option<u8>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Accepts only the palette colors; any other value degrades to `None`.
fn deserialize_color<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_norway::Value>::deserialize(deserializer)?;
    Ok(value
        .as_ref()
        .and_then(serde_norway::Value::as_str)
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
    // Windows editors (Notepad, PowerShell) may prefix a UTF-8 BOM; without
    // stripping it the first line is `\u{feff}---` and the whole note is
    // treated as unparsable (i.e. it silently disappears from the list).
    let normalized = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");

    let mut lines = normalized.split('\n');
    if lines.next().map(str::trim_end) != Some("---") {
        return Err(NoteParseError);
    }

    let rest: Vec<&str> = lines.collect();
    let close = rest
        .iter()
        .position(|line| line.trim_end() == "---")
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

    let mut note: Note = serde_norway::from_str(&yaml).map_err(|_| NoteParseError)?;
    note.body = body;
    Ok(note)
}

/// Renders a note as `---\n<yaml>---\n\n<body>`.
pub fn serialize(note: &Note) -> String {
    let yaml = serde_norway::to_string(note).expect("note serialization is infallible");
    // The file always ends with a newline, and `parse` drops exactly one, so
    // `parse(&serialize(&n)) == n` holds even for a body ending in "\n".
    format!("---\n{}---\n\n{}\n", yaml, note.body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_body_starting_with_delimiters() {
        let n = Note {
            id: "01J".into(),
            created: "2026-12-10T14:03:22+08:00".into(),
            updated: "2026-12-10T14:03:22+08:00".into(),
            source_url: Some("https://x.com/a".into()),
            source_title: Some("示例 — 页面".into()),
            source_app: None,
            color: Some("purple".into()),
            pinned: false,
            secret: false,
            body: "---\nghp_abc\n中文 🎉".into(),
            ..Default::default()
        };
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
        let n = Note {
            body: "line  ".into(),
            ..Default::default()
        };
        let back = parse(&serialize(&n)).unwrap();
        assert_eq!(back.body, "line  ");
        assert_eq!(back, n);
    }

    #[test]
    fn a_body_ending_in_a_newline_survives_a_roundtrip() {
        let n = Note {
            body: "line\n".into(),
            ..Default::default()
        };
        let back = parse(&serialize(&n)).unwrap();
        assert_eq!(back.body, "line\n");
        assert_eq!(back, n);
    }

    #[test]
    fn a_utf8_bom_does_not_hide_the_note() {
        let n = Note {
            id: "BOM".into(),
            body: "kept".into(),
            ..Default::default()
        };
        let raw = format!("\u{feff}{}", serialize(&n));
        let back = parse(&raw).unwrap();
        assert_eq!(back.body, "kept");
        assert_eq!(back.id, "BOM");
    }

    #[test]
    fn a_delimiter_with_trailing_spaces_still_closes_the_front_matter() {
        let raw = "---\nid: X\n---   \n\nbody\n";
        let back = parse(raw).unwrap();
        assert_eq!(back.body, "body");
    }

    #[test]
    fn encrypted_note_roundtrip() {
        let n = Note {
            encrypted: true,
            crypto: Some(NoteCrypto {
                alg: "aes-256-gcm".into(),
                nonce: "abc".into(),
                aad_version: Some(2),
            }),
            body: "Y2lwaGVy".into(),
            secret: true,
            ..Default::default()
        };
        let back = parse(&serialize(&n)).unwrap();
        assert!(back.encrypted);
        assert_eq!(back.crypto, n.crypto);
        assert_eq!(back.body, "Y2lwaGVy");
    }

    #[test]
    fn plain_note_has_no_crypto_fields() {
        let n = Note {
            body: "x".into(),
            ..Default::default()
        };
        let raw = serialize(&n);
        assert!(!raw.contains("encrypted"));
        assert!(!raw.contains("crypto"));
        assert!(!raw.contains("excerpt"));
    }

    #[test]
    fn excerpt_flag_roundtrips() {
        let n = Note {
            excerpt: true,
            body: "quoted".into(),
            ..Default::default()
        };
        let back = parse(&serialize(&n)).unwrap();
        assert!(back.excerpt);
        assert!(serialize(&n).contains("excerpt: true"));
    }
}
