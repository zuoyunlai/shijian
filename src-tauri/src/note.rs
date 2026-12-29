use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

const VALID_COLORS: [&str; 7] = [
    "yellow", "green", "pink", "purple", "blue", "gray", "charcoal",
];

/// Front-matter keys 拾笺 writes itself. Every other key belongs to the user and
/// is preserved verbatim (see [`RawField`]).
const MANAGED_KEYS: [&str; 17] = [
    "id",
    "created",
    "updated",
    "sourceUrl",
    "sourceTitle",
    "sourceApp",
    "color",
    "pinned",
    "secret",
    "categoryOverride",
    "excerpt",
    "tags",
    "duplicateAck",
    "encrypted",
    "crypto",
    "importKey",
    "template",
];

/// Built-in templates a note may be filed under. The field layout lives in
/// the frontend (`src/lib/templates.ts`); the backend only stores the id so
/// cards, filters and the editor agree on what kind of note this is.
pub const VALID_TEMPLATES: [&str; 5] = ["login", "apikey", "bank", "id", "todo"];

/// Templates that hold credentials: they are filed as secrets (and encrypted
/// when the vault is unlocked). The `todo` template is an ordinary note whose
/// body is a GFM task list.
pub const CREDENTIAL_TEMPLATES: [&str; 4] = ["login", "apikey", "bank", "id"];

/// Whether notes created from `template` must be treated as secrets.
pub fn is_credential_template(template: &str) -> bool {
    CREDENTIAL_TEMPLATES.contains(&template)
}

/// How many tags one note may carry. The chips and the card footer both render
/// the list, so an unbounded one would become a layout problem, not a feature.
pub const MAX_TAGS: usize = 32;
/// Longest single tag, in characters.
pub const MAX_TAG_CHARS: usize = 40;

/// One front-matter block 拾笺 does not manage, kept exactly as the user wrote it.
///
/// Obsidian users add properties such as `tags` or `aliases` to the same files
/// 拾笺 writes. [`Note`] only knows its own fields, so without this every save
/// would silently delete those lines — worse than not supporting Obsidian at
/// all. Blocks are stored as text, not as parsed YAML, so quoting, flow style
/// and multi-line values survive a save unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawField {
    /// The block's top-level key without surrounding quotes; empty for lines
    /// that precede the first key (a leading comment).
    pub key: String,
    /// The block's lines, LF-normalized, joined by `\n`.
    pub raw: String,
}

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
    /// Free-form labels, written as a `tags:` list so Obsidian reads them as
    /// tags too. Only the user's confirmation ever adds one (the assistant
    /// proposes them); see [`normalize_tags`] for what a stored tag may be.
    #[serde(
        default,
        deserialize_with = "deserialize_tags",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub tags: Vec<String>,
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
    /// Which built-in credential template this note was created from
    /// (`login`, `apikey`, `bank`, `id`). The structured fields live in the
    /// body; the id lets the card render them by label and mask the sensitive
    /// ones. Absent on ordinary notes.
    #[serde(
        default,
        deserialize_with = "deserialize_template",
        skip_serializing_if = "Option::is_none"
    )]
    pub template: Option<String>,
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
    /// Front-matter blocks 拾笺 does not manage, written back after its own keys
    /// in the order they were read. Skipped on the wire: the UI never needs
    /// them, and a stale copy must not be able to overwrite the file.
    #[serde(skip)]
    pub extra: Vec<RawField>,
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

/// Trims, drops empties and `#` prefixes, de-duplicates and caps a tag list.
///
/// Obsidian writes tags with a leading `#` in the body but without one in front
/// matter; accepting both means a hand-edited file and the UI agree on what "the
/// same tag" is. Inner whitespace collapses to one space because a chip
/// containing a newline breaks the card layout.
pub fn normalize_tags<I: IntoIterator<Item = String>>(tags: I) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let cleaned = tag.trim().trim_start_matches('#').trim();
        let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() {
            continue;
        }
        let cleaned: String = cleaned.chars().take(MAX_TAG_CHARS).collect();
        if out.iter().any(|kept| kept.eq_ignore_ascii_case(&cleaned)) {
            continue;
        }
        out.push(cleaned);
        if out.len() >= MAX_TAGS {
            break;
        }
    }
    out
}

/// Accepts a YAML list or a single string; anything else degrades to an empty
/// list.
///
/// A hand-written `tags: foo` or a list of numbers must never make the whole
/// note unparsable — that would remove the note from the app, which is far worse
/// than losing a tag.
fn deserialize_tags<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_norway::Value>::deserialize(deserializer)?;
    let tags: Vec<String> = match value.as_ref() {
        Some(serde_norway::Value::String(text)) => vec![text.clone()],
        Some(serde_norway::Value::Sequence(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    };
    Ok(normalize_tags(tags))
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

/// Accepts only the built-in template ids; any other value degrades to `None`
/// so a hand-edited or future template never makes the note unparsable.
fn deserialize_template<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_norway::Value>::deserialize(deserializer)?;
    Ok(value
        .as_ref()
        .and_then(serde_norway::Value::as_str)
        .map(str::to_owned)
        .filter(|template| VALID_TEMPLATES.contains(&template.as_str())))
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
    note.extra = unmanaged_blocks(&yaml);
    Ok(note)
}

/// Renders a note as `---\n<yaml>---\n\n<body>`.
pub fn serialize(note: &Note) -> String {
    let managed = serde_norway::to_string(note).expect("note serialization is infallible");
    // User properties follow 拾笺's own keys and are copied byte-for-byte. A
    // key-less leading comment has to stay at the top of the front matter.
    let mut lead = String::new();
    let mut tail = String::new();
    for field in &note.extra {
        let block = if field.key.is_empty() {
            &mut lead
        } else {
            &mut tail
        };
        block.push_str(&field.raw);
        block.push('\n');
    }
    // The file always ends with a newline, and `parse` drops exactly one, so
    // `parse(&serialize(&n)) == n` holds even for a body ending in "\n".
    format!("---\n{lead}{managed}{tail}---\n\n{}\n", note.body)
}

fn is_managed_key(key: &str) -> bool {
    MANAGED_KEYS.contains(&key)
}

/// The top-level YAML key a line declares, if it declares one.
///
/// Kept deliberately shallow: an unmanaged block is copied verbatim, so this
/// only has to find where one block ends. A key line starts at column 0, is not
/// a comment, and ends its key at the first `:`. Quoted keys are unquoted so
/// that `"id": x` is recognised as 拾笺's own key and never duplicated.
///
/// A YAML list item (`- value`) is never a top-level key, even when the value
/// contains a colon: serde_norway writes list items at column 0 under their
/// key (`tags:\n- agent:github`), and treating `- agent:github` as the key
/// `- agent` made `unmanaged_blocks` copy it as an extra field, which
/// duplicated it on the next save and corrupted the front matter.
fn top_level_key(line: &str) -> Option<String> {
    if line.starts_with([' ', '\t', '#']) || line == "-" || line.starts_with("- ") {
        return None;
    }
    let (key, _) = line.split_once(':')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some(key.trim_matches(['"', '\'']).to_owned())
}

/// Splits front matter into `key:` blocks and returns the ones 拾笺 does not own.
///
/// An indented or blank line belongs to the block above it, so `tags:\n  - a`
/// comes back whole. A comment at column 0 belongs to the key *below* it — that
/// is the line it documents — so a comment above a user property is kept with
/// it instead of being dropped along with one of 拾笺's own keys. Lines before
/// the first key are returned as a key-less block, which keeps a hand-written
/// comment at the top of the front matter.
fn unmanaged_blocks(yaml: &str) -> Vec<RawField> {
    let mut extra = Vec::new();
    let mut current: Option<(String, Vec<&str>)> = None;
    let mut pending: Vec<&str> = Vec::new();
    let mut seen_key = false;

    for line in yaml.split('\n') {
        match top_level_key(line) {
            Some(key) => {
                if let Some((key, lines)) = current.take() {
                    push_unmanaged(&mut extra, key, &lines);
                }
                let mut lines = std::mem::take(&mut pending);
                if !seen_key && !lines.is_empty() {
                    push_unmanaged(&mut extra, String::new(), &lines);
                    lines.clear();
                }
                lines.push(line);
                current = Some((key, lines));
                seen_key = true;
            }
            None if line.starts_with('#') && seen_key => pending.push(line),
            None => match current.as_mut() {
                Some((_, lines)) => lines.push(line),
                None => pending.push(line),
            },
        }
    }
    if !pending.is_empty() {
        match current.as_mut() {
            Some((_, lines)) => lines.extend(pending),
            None => push_unmanaged(&mut extra, String::new(), &pending),
        }
    }
    if let Some((key, lines)) = current {
        push_unmanaged(&mut extra, key, &lines);
    }
    extra
}

fn push_unmanaged(extra: &mut Vec<RawField>, key: String, lines: &[&str]) {
    if !is_managed_key(&key) {
        extra.push(RawField {
            key,
            raw: lines.join("\n"),
        });
    }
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
    fn template_roundtrips_and_unknown_values_degrade() {
        let n = Note {
            template: Some("login".into()),
            body: "site: https://example.com".into(),
            ..Default::default()
        };
        let back = parse(&serialize(&n)).unwrap();
        assert_eq!(back, n);
        assert!(serialize(&n).contains("template: login"));
        let raw = "---\nid: 01J\ncreated: t\nupdated: t\ntemplate: mysterious\n---\n\nb\n";
        assert_eq!(parse(raw).unwrap().template, None);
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

    /// The properties an Obsidian user added must survive a save, as written:
    /// same value, same quoting, same flow/block style.
    #[test]
    fn unknown_front_matter_fields_roundtrip_verbatim() {
        let raw = "---\nid: 01J\ncreated: t\nupdated: t\ntopics: [a, \"b c\"]\n\
                   aliases:\n  - Home\n  - 'Work'\ncssclasses: wide  # 自定义\n---\n\n正文\n";
        let n = parse(raw).unwrap();
        assert_eq!(
            n.extra,
            vec![
                RawField {
                    key: "topics".into(),
                    raw: "topics: [a, \"b c\"]".into()
                },
                RawField {
                    key: "aliases".into(),
                    raw: "aliases:\n  - Home\n  - 'Work'".into()
                },
                RawField {
                    key: "cssclasses".into(),
                    raw: "cssclasses: wide  # 自定义".into()
                },
            ]
        );

        let back = parse(&serialize(&n)).unwrap();
        assert_eq!(back.extra, n.extra, "a save must not rewrite user fields");
        assert_eq!(back, n);
        let text = serialize(&n);
        assert!(text.contains("topics: [a, \"b c\"]"));
        assert!(text.contains("aliases:\n  - Home\n  - 'Work'"));
        assert_eq!(text.matches("topics:").count(), 1, "no duplicated key");
    }

    /// A property 拾笺 has never heard of must not cost the note its body, and
    /// must not change any field 拾笺 does manage.
    #[test]
    fn unknown_fields_do_not_disturb_managed_fields() {
        let raw = "---\nid: 01J\ncreated: c\nupdated: u\npinned: true\nrating: 5\n---\n\nbody\n";
        let n = parse(raw).unwrap();
        assert_eq!(n.id, "01J");
        assert_eq!(n.created, "c");
        assert!(n.pinned);

        let mut edited = n.clone();
        edited.body = "edited".into();
        edited.updated = "u2".into();
        let back = parse(&serialize(&edited)).unwrap();
        assert_eq!(back.body, "edited");
        assert_eq!(back.updated, "u2");
        assert_eq!(back.extra.len(), 1);
        assert_eq!(back.extra[0].raw, "rating: 5");
    }

    /// A hand-written comment above the properties stays above them.
    #[test]
    fn a_leading_front_matter_comment_stays_on_top() {
        let raw = "---\n# 手写备注\nid: 01J\ncreated: t\nupdated: t\nmood: calm\n---\n\nx\n";
        let n = parse(raw).unwrap();
        let text = serialize(&n);
        assert!(text.starts_with("---\n# 手写备注\nid: "), "{text}");
        assert!(text.contains("mood: calm"));
        assert_eq!(parse(&text).unwrap().extra, n.extra);
    }

    /// A comment above a user property documents that property, so it travels
    /// with it instead of dying with the key 拾笺 rewrites above it.
    #[test]
    fn a_comment_above_a_user_property_travels_with_it() {
        let raw = "---\nid: 01J\ncreated: t\nupdated: t\n# 我加的分类\ntopics: [a]\n---\n\nx\n";
        let n = parse(raw).unwrap();
        assert_eq!(n.extra.len(), 1);
        assert_eq!(n.extra[0].raw, "# 我加的分类\ntopics: [a]");
        let text = serialize(&n);
        assert!(text.contains("# 我加的分类\ntopics: [a]\n---"), "{text}");
        assert_eq!(parse(&text).unwrap(), n);
    }

    /// A quoted spelling of one of 拾笺's own keys is the same YAML key: writing
    /// both would produce a duplicate-key file that no longer parses.
    #[test]
    fn a_quoted_managed_key_is_not_written_twice() {
        let raw = "---\n\"id\": 01J\n\"created\": t\nupdated: t\n---\n\nx\n";
        let n = parse(raw).unwrap();
        assert!(n.extra.is_empty());
        assert_eq!(n.id, "01J");
        let text = serialize(&n);
        assert_eq!(text.matches("id:").count(), 1, "{text}");
        assert_eq!(parse(&text).unwrap(), n);
    }

    /// CRLF files (edited on Windows or synced from another machine) keep the
    /// user's properties through a save; only the line endings normalize.
    #[test]
    fn unknown_fields_survive_crlf_normalization() {
        let raw =
            "---\r\nid: 01J\r\ncreated: t\r\nupdated: t\r\ntopics:\r\n  - a\r\n---\r\n\r\nbody\r\n";
        let n = parse(raw).unwrap();
        let back = parse(&serialize(&n)).unwrap();
        assert_eq!(back, n);
        assert!(serialize(&n).contains("topics:\n  - a\n---"));
    }

    /// 拾笺's own keys come first in a fixed order; user properties follow them.
    #[test]
    fn managed_keys_are_written_before_user_properties() {
        let raw = "---\nmood: calm\nid: 01J\ncreated: t\nupdated: t\n---\n\nx\n";
        let n = parse(raw).unwrap();
        let text = serialize(&n);
        let id_at = text.find("id:").unwrap();
        let mood_at = text.find("mood:").unwrap();
        assert!(id_at < mood_at, "{text}");
        assert_eq!(parse(&text).unwrap().extra, n.extra);
    }

    #[test]
    fn tags_are_managed_and_roundtrip_as_a_list() {
        let n = Note {
            tags: vec!["采购".into(), "季度报表".into()],
            ..Default::default()
        };
        let text = serialize(&n);
        assert!(text.contains("tags:"), "{text}");
        // A managed key must not also be kept as a raw user block (duplicate key).
        assert_eq!(text.matches("tags:").count(), 1, "{text}");
        let back = parse(&text).unwrap();
        assert_eq!(back.tags, n.tags);
        assert!(back.extra.is_empty());
    }

    #[test]
    fn an_empty_tag_list_writes_no_key() {
        let n = Note::default();
        assert!(!serialize(&n).contains("tags:"));
    }

    /// A tag with a colon (`agent:github`) must round-trip like any other tag.
    ///
    /// serde_norway writes list items at column 0; treating `- agent:github`
    /// as a top-level key made `unmanaged_blocks` keep it as an extra field,
    /// duplicating it on the next save and corrupting the front matter.
    #[test]
    fn tags_with_colons_roundtrip_without_duplication() {
        let n = Note {
            tags: vec!["agent:github".into(), "工作".into()],
            ..Default::default()
        };
        let text = serialize(&n);
        assert_eq!(text.matches("agent:github").count(), 1, "{text}");
        let back = parse(&text).unwrap();
        assert_eq!(back.tags, n.tags);
        assert!(back.extra.is_empty(), "extra: {:?}", back.extra);
        // 再存一次（第二次 serialize）也不会多出来。
        let again = serialize(&back);
        assert_eq!(again.matches("agent:github").count(), 1, "{again}");
        assert_eq!(parse(&again).unwrap().tags, n.tags);
    }

    /// Hand-written front matter is not always a clean list; a note must never
    /// become unparsable over its tags.
    #[test]
    fn tags_tolerate_odd_hand_written_values() {
        let one = parse("---\nid: 01J\ncreated: t\nupdated: t\ntags: 工作\n---\n\nx\n").unwrap();
        assert_eq!(one.tags, vec!["工作"]);

        let mixed = parse(
            "---\nid: 01J\ncreated: t\nupdated: t\ntags:\n  - 3\n  - true\n  - 工作\n---\n\nx\n",
        )
        .unwrap();
        assert_eq!(mixed.tags, vec!["工作"], "非字符串项被丢掉");

        let scalar = parse("---\nid: 01J\ncreated: t\nupdated: t\ntags: 42\n---\n\nx\n").unwrap();
        assert!(scalar.tags.is_empty());
    }

    #[test]
    fn normalize_tags_trims_and_dedupes() {
        let tags = normalize_tags([
            "  #采购 ".to_string(),
            "采购".to_string(),
            "".to_string(),
            "季度   报表".to_string(),
            "#".to_string(),
        ]);
        assert_eq!(tags, vec!["采购", "季度 报表"]);
    }

    #[test]
    fn normalize_tags_caps_count_and_length() {
        let many: Vec<String> = (0..MAX_TAGS + 5).map(|i| format!("t{i}")).collect();
        assert_eq!(normalize_tags(many).len(), MAX_TAGS);
        let long = normalize_tags([format!("长{}", "字".repeat(MAX_TAG_CHARS))]);
        assert_eq!(long[0].chars().count(), MAX_TAG_CHARS);
    }
}
