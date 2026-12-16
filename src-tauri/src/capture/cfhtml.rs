//! Parser for a Windows `HTML Format` clipboard payload (CF_HTML).
//!
//! Two things are useful in such a payload: the `SourceURL:` header line (which
//! page a copied fragment came from) and the fragment itself. The header also
//! carries `StartFragment`/`EndFragment` **byte** offsets into the payload, so
//! the selected text can be recovered without touching the network.
//!
//! The offsets are byte offsets, so all slicing happens on the raw `[u8]`;
//! decoding first and slicing the resulting `String` would misplace them.

/// The header block is small; searching the first 4 KiB keeps a malformed,
/// oversized payload from being scanned in full.
const HEADER_LIMIT: usize = 4096;
/// Longest fragment worth converting. A CF_HTML payload can legally carry a
/// whole document; the scan builds a `Vec<char>` (4× the bytes), so an
/// unbounded fragment would stall the clipboard thread on a huge copy.
const FRAGMENT_LIMIT: usize = 1024 * 1024;
/// Longest plausible tag. Past this, a `<` is punctuation rather than markup.
const TAG_LIMIT: usize = 2048;
/// Marks the start and end of `<pre>` content while it travels through the
/// scanner: control characters that real clipboard text cannot legitimately
/// carry, so they cannot collide with content.
const PRE_START: char = '\u{1}';
const PRE_END: char = '\u{2}';

const KEY: &str = "sourceurl:";

/// Extracts `SourceURL:` from a CF_HTML payload. The match is case-insensitive
/// and must begin inside the first 4 KiB; the value runs to the next CR or LF,
/// is trimmed, and must be an `http(s)` URL. Anything else yields `None`.
pub fn source_url_from_cf_html(raw: &[u8]) -> Option<String> {
    let window = &raw[..raw.len().min(HEADER_LIMIT)];
    let text = String::from_utf8_lossy(window);
    let lower = text.to_ascii_lowercase();
    let start = lower.find(KEY)? + KEY.len();
    let rest = &text[start..];
    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
    let value = rest[..end].trim();
    if value.starts_with("http://") || value.starts_with("https://") {
        Some(value.to_owned())
    } else {
        None
    }
}

/// The plain text the user selected, or `None` when the payload carries no
/// usable fragment.
///
/// Chromium-based applications (browsers, Electron and WebView2 apps) always
/// write `StartFragment`/`EndFragment`; the format makes them optional, so a
/// payload without them falls back to the whole `StartHTML`..`EndHTML` region,
/// and anything unparsable yields `None` so the caller can use plain clipboard
/// text instead. It never returns a partially decoded fragment.
pub fn fragment_from_cf_html(raw: &[u8]) -> Option<String> {
    let (start, end) = fragment_span(raw)?;
    // Truncation happens on the byte slice; a cut inside a multi-byte char
    // just becomes a replacement character in the lossy decode.
    let fragment = &raw[start..end.min(start + FRAGMENT_LIMIT)];
    let html = String::from_utf8_lossy(fragment);
    let text = tidy(&html_to_text(&html));
    if text.is_empty() { None } else { Some(text) }
}

/// Byte span of the fragment inside `raw`.
fn fragment_span(raw: &[u8]) -> Option<(usize, usize)> {
    let window = &raw[..raw.len().min(HEADER_LIMIT)];
    let header = String::from_utf8_lossy(window);

    // Preferred: the explicit fragment markers.
    if let (Some(start), Some(end)) = (
        header_number(&header, "startfragment:"),
        header_number(&header, "endfragment:"),
    ) && start < end
        && end <= raw.len()
    {
        return Some((start, end));
    }
    // Fallback: the whole HTML region.
    if let (Some(start), Some(end)) = (
        header_number(&header, "starthtml:"),
        header_number(&header, "endhtml:"),
    ) && start < end
        && end <= raw.len()
    {
        return Some((start, end));
    }
    None
}

/// Reads one header value (case-insensitive key) from the first match.
fn header_value<'a>(header: &'a str, key: &str) -> Option<&'a str> {
    let lower = header.to_ascii_lowercase();
    let start = lower.find(key)? + key.len();
    let rest = &header[start..];
    let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
    Some(rest[..end].trim())
}

fn header_number(header: &str, key: &str) -> Option<usize> {
    header_value(header, key)?.parse::<usize>().ok()
}

/// Strips tags from an HTML fragment and decodes the entities that appear in
/// copied text. Content of `script`/`style`/`head` is dropped: it is markup,
/// not something the user selected.
fn html_to_text(html: &str) -> String {
    let chars: Vec<char> = html.chars().collect();
    let mut out = String::with_capacity(html.len());
    let mut i = 0usize;
    let mut suppress = 0usize;
    let mut in_pre = 0usize;

    while i < chars.len() {
        if chars[i] == '<' {
            let Some(tag) = scan_tag(&chars, i) else {
                // `a < b` in prose, not markup: keep the character.
                if suppress == 0 {
                    out.push('<');
                }
                i += 1;
                continue;
            };
            let closing = tag.text.starts_with('/');
            let self_closing = tag.text.trim_end().ends_with('/');
            let name: String = tag
                .text
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();

            match name.as_str() {
                // Copied code keeps its indentation: tidy() trims every line, so
                // <pre> content is marked here and left alone there.
                "pre" => {
                    if self_closing {
                        // nothing to mark
                    } else if closing {
                        in_pre = in_pre.saturating_sub(1);
                        out.push(PRE_END);
                    } else {
                        in_pre += 1;
                        out.push(PRE_START);
                    }
                }
                "script" | "style" | "head" => {
                    // A self-closing `<script/>` never closes, so opening it
                    // would suppress the rest of the fragment.
                    if self_closing {
                        // nothing to suppress
                    } else if closing {
                        suppress = suppress.saturating_sub(1);
                    } else {
                        suppress += 1;
                    }
                }
                "br" | "p" | "div" | "li" | "tr" | "blockquote" | "h1" | "h2" | "h3" | "h4"
                | "h5" | "h6"
                    if suppress == 0 =>
                {
                    out.push('\n');
                }
                _ => {}
            }
            i = tag.end + 1;
            continue;
        }
        if suppress == 0 && !matches!(chars[i], PRE_START | PRE_END) {
            // A payload could contain these control characters; they are
            // markers, not content, so they are never copied through.
            out.push(chars[i]);
        }
        i += 1;
    }

    decode_entities(&out)
}

/// A markup tag found at `start` (a `<`).
struct ScannedTag {
    /// Text between `<` and `>`.
    text: String,
    /// Index of the closing `>`.
    end: usize,
}

/// Reads one tag from `chars[start] == '<'`, or `None` when this `<` is not
/// markup.
///
/// Four shapes are rejected on purpose:
///   * `a < b` in prose — the next character is not a tag opener;
///   * an unterminated `<…` (no `>` within [`TAG_LIMIT`]) — swallowing the rest
///     of the fragment was how one stray `<` could delete a whole note;
///   * `<!-- … -->`, `<!DOCTYPE …>`, `<? … ?>` — dropped whole, because their
///     contents are instructions, not text the user selected;
///   * a `>` inside a quoted attribute value — the old scanner stopped there and
///     let the rest of the attribute leak into the note.
fn scan_tag(chars: &[char], start: usize) -> Option<ScannedTag> {
    let next = *chars.get(start + 1)?;
    let opens_tag = next.is_ascii_alphabetic() || matches!(next, '/' | '!' | '?');
    if !opens_tag {
        return None;
    }

    // `<!-- … -->`: the `>` of `-->` is the only real terminator.
    if next == '!' && chars.get(start + 2) == Some(&'-') && chars.get(start + 3) == Some(&'-') {
        let mut index = start + 4;
        while index + 2 < chars.len() {
            if chars[index] == '-' && chars[index + 1] == '-' && chars[index + 2] == '>' {
                return Some(ScannedTag {
                    text: "!--comment--".to_owned(),
                    end: index + 2,
                });
            }
            index += 1;
        }
        return None;
    }

    let limit = (start + TAG_LIMIT).min(chars.len());
    let mut quote: Option<char> = None;
    for index in start + 1..limit {
        let ch = chars[index];
        match quote {
            Some(expected) => {
                if ch == expected {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '>' => {
                    return Some(ScannedTag {
                        text: chars[start + 1..index].iter().collect(),
                        end: index,
                    });
                }
                _ => {}
            },
        }
    }
    None
}

/// Decodes the named and numeric entities that turn up in copied fragments.
/// An unrecognised `&…` is left exactly as it was.
fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        // A real entity is short; a stray '&' in code or a URL is not.
        let candidate = after.find(';').filter(|semi| *semi <= 10);
        let decoded = candidate.and_then(|semi| {
            let entity = &after[..semi];
            let ch = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                // Typography that browsers emit into copied text; without
                // these the note kept the raw `&mdash;` spelling.
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                "ldquo" | "rdquo" => Some('"'),
                "lsquo" | "rsquo" => Some('\''),
                "laquo" => Some('«'),
                "raquo" => Some('»'),
                "times" => Some('×'),
                "middot" => Some('·'),
                "bull" => Some('•'),
                "deg" => Some('°'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                _ => {
                    if let Some(hex) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                    {
                        numeric_entity(u32::from_str_radix(hex, 16).ok())
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        numeric_entity(dec.parse::<u32>().ok())
                    } else {
                        None
                    }
                }
            };
            ch.map(|ch| (ch, semi))
        });

        match decoded {
            Some((ch, semi)) => {
                out.push(ch);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A numeric entity, refusing control characters.
///
/// `&#0;` used to decode to a NUL byte and `&#7;` to a bell: both then landed
/// in the note body, where they break search and look like corruption. Tab,
/// newline and carriage return are the only controls kept.
fn numeric_entity(code: Option<u32>) -> Option<char> {
    let ch = char::from_u32(code?)?;
    if ch.is_control() && !matches!(ch, '\t' | '\n' | '\r') {
        return None;
    }
    Some(ch)
}

/// Trims each line, drops leading/trailing blank lines, and collapses runs of
/// blank lines. A copied paragraph should read like the paragraph, not like the
/// markup it came from.
fn tidy(text: &str) -> String {
    // Split on the <pre> markers first: inside them whitespace is meaningful
    // (copied code, aligned tables), outside it is markup noise.
    let mut segments: Vec<(bool, String)> = Vec::new();
    let mut in_pre = false;
    let mut buffer = String::new();
    for ch in text.chars() {
        match ch {
            PRE_START => {
                segments.push((in_pre, std::mem::take(&mut buffer)));
                in_pre = true;
            }
            PRE_END => {
                segments.push((in_pre, std::mem::take(&mut buffer)));
                in_pre = false;
            }
            _ => buffer.push(ch),
        }
    }
    segments.push((in_pre, buffer));

    let mut lines: Vec<String> = Vec::new();
    for (inside_pre, segment) in segments {
        if inside_pre {
            // Keep the lines verbatim, only normalising line endings and
            // dropping the blank edges the surrounding markup produced.
            let mut kept: Vec<String> = segment
                .lines()
                .map(|line| line.trim_end_matches('\r').to_owned())
                .collect();
            // Drop leading blank lines in one pass: the previous
            // `while ... { kept.remove(0) }` was O(n²) — every remove(0) shifts
            // the whole vector — so a 1 MiB <pre> of blank lines could freeze
            // the synchronous clipboard command on the UI thread.
            let skip = kept
                .iter()
                .position(|line| !line.trim().is_empty())
                .unwrap_or(kept.len());
            kept.drain(..skip);
            while kept.last().is_some_and(|line| line.trim().is_empty()) {
                kept.pop();
            }
            lines.extend(kept);
            continue;
        }
        for line in segment.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() && lines.last().is_none_or(|last| last.is_empty()) {
                continue;
            }
            lines.push(trimmed.to_owned());
        }
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a CF_HTML payload from an HTML fragment and an optional source URL.
    ///
    /// The offsets are byte offsets into the finished payload, so they are
    /// computed from the header length; every field is fixed width, which makes
    /// the two converge immediately.
    fn payload(fragment_html: &str, url: Option<&str>) -> Vec<u8> {
        let prefix = "<html><body><!--StartFragment-->";
        let html = format!(
            "<html><body><!--StartFragment-->{fragment_html}<!--EndFragment--></body></html>"
        );

        let build = |start: usize, end: usize| {
            let mut header = String::from("Version:0.9\r\n");
            header.push_str("StartHTML:0000000000\r\n");
            header.push_str("EndHTML:0000000000\r\n");
            header.push_str(&format!("StartFragment:{start:010}\r\n"));
            header.push_str(&format!("EndFragment:{end:010}\r\n"));
            if let Some(url) = url {
                header.push_str(&format!("SourceURL:{url}\r\n"));
            }
            header
        };

        // Fixed-width numbers mean the header length does not depend on the
        // values it carries, so one pass is enough.
        let base = build(0, 0).len();
        let start = base + prefix.len();
        let end = start + fragment_html.len();

        let mut raw = build(start, end).into_bytes();
        raw.extend_from_slice(html.as_bytes());
        raw
    }

    #[test]
    fn parses_source_url_header() {
        let raw = b"Version:0.9\r\nStartHTML:0000000105\r\nSourceURL:https://github.com/settings/tokens\r\n<html>...";
        assert_eq!(
            source_url_from_cf_html(raw).as_deref(),
            Some("https://github.com/settings/tokens")
        );
        assert_eq!(source_url_from_cf_html(b"Version:0.9\r\n<html>"), None);
        assert_eq!(
            source_url_from_cf_html(b"sourceurl: https://a.com/x \r\n"),
            Some("https://a.com/x".into())
        );
        let mut late = Vec::new();
        late.extend(std::iter::repeat_n(b'x', 5000));
        late.extend_from_slice(b"SourceURL:https://late.com\r\n");
        assert_eq!(source_url_from_cf_html(&late), None); // 超过 4096 字节不认
    }

    #[test]
    fn rejects_non_http_values() {
        assert_eq!(source_url_from_cf_html(b"SourceURL:file:///C:/x"), None);
        assert_eq!(source_url_from_cf_html(b"SourceURL: \r\n"), None);
    }

    #[test]
    fn extracts_the_selected_fragment_as_text() {
        let raw = payload("你好 <b>世界</b>", Some("https://example.com/a"));
        assert_eq!(fragment_from_cf_html(&raw).as_deref(), Some("你好 世界"));
        assert_eq!(
            source_url_from_cf_html(&raw).as_deref(),
            Some("https://example.com/a")
        );
    }

    #[test]
    fn decodes_entities_and_keeps_unknown_ones() {
        let raw = payload("a &amp; b &lt;c&gt; &#39;d&#39; &nbsp;e &f;", None);
        assert_eq!(
            fragment_from_cf_html(&raw).as_deref(),
            Some("a & b <c> 'd'  e &f;")
        );
    }

    /// Copied code keeps its indentation; the surrounding prose does not.
    #[test]
    fn pre_content_keeps_its_indentation() {
        let raw = payload(
            "<p>说明</p><pre>fn main() {\n    let x = 1;\n        nested();\n}</pre>",
            None,
        );
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(text.contains("说明"), "prose survives: {text}");
        let code = text.split("fn main() {").nth(1).unwrap_or_default();
        assert!(
            code.contains("    let x = 1;"),
            "four spaces must survive: {text:?}"
        );
        assert!(
            code.contains("        nested();"),
            "deeper indentation must survive: {text:?}"
        );
    }

    /// A copy that is only a code block should not arrive striped of nesting,
    /// which was the visible symptom: every line started at column zero.
    #[test]
    fn a_pure_code_fragment_keeps_nesting() {
        let raw = payload(
            "<pre>if (a) {\n    if (b) {\n        done();\n    }\n}</pre>",
            None,
        );
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(
            text.starts_with("if (a) {"),
            "no leading blank line: {text:?}"
        );
        assert!(
            text.contains("\n        done();"),
            "inner indent kept: {text:?}"
        );
    }

    /// Markers are an implementation detail: they must never reach the note,
    /// even when the payload contains the same control characters.
    #[test]
    fn marker_characters_never_reach_the_note() {
        let raw = payload("a\u{1}b<pre>c\u{2}d</pre>e", None);
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(!text.contains('\u{1}'), "start marker leaked: {text:?}");
        assert!(!text.contains('\u{2}'), "end marker leaked: {text:?}");
    }

    /// A `>` inside an attribute is not the end of the tag: the old scanner
    /// stopped there and let the rest of the attribute into the note.
    #[test]
    fn a_greater_than_inside_an_attribute_does_not_end_the_tag() {
        let raw = payload(r#"<span title="a > b">选中</span>"#, None);
        assert_eq!(fragment_from_cf_html(&raw).as_deref(), Some("选中"));
    }

    /// Comments and doctype declarations are instructions, not selected text.
    #[test]
    fn comments_and_declarations_are_dropped() {
        let raw = payload("<!DOCTYPE html><!-- hidden note -->可见", None);
        assert_eq!(fragment_from_cf_html(&raw).as_deref(), Some("可见"));
    }

    /// `<script/>` never closes, so suppressing on it would swallow the rest.
    #[test]
    fn a_self_closing_script_does_not_swallow_the_fragment() {
        let raw = payload("<script/>正文仍然在", None);
        assert_eq!(fragment_from_cf_html(&raw).as_deref(), Some("正文仍然在"));
    }

    /// `a < b` in prose is not markup; the old scanner deleted everything after it.
    #[test]
    fn an_isolated_less_than_stays_in_the_text() {
        let raw = payload("1 < 2 且 a < b", None);
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(text.contains("1 < 2"), "isolated '<' must survive: {text}");
        assert!(text.contains("a < b"), "isolated '<' must survive: {text}");
    }

    /// A stray `<` with no closing `>` must not erase the fragment.
    #[test]
    fn an_unterminated_tag_does_not_eat_the_fragment() {
        let mut html = String::from("开头<未闭合的标签 ");
        html.push_str(&"内容".repeat(2000));
        let raw = payload(&html, None);
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(text.starts_with("开头"), "text must survive: {text}");
        assert!(text.len() > 100, "the fragment must not be emptied");
    }

    /// Control entities used to become real control bytes in the note body.
    #[test]
    fn numeric_entities_reject_control_characters() {
        let raw = payload("a&#0;b&#7;c&#9;d", None);
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(!text.contains('\u{0}'), "NUL must not reach the note");
        assert!(!text.contains('\u{7}'), "bell must not reach the note");
        assert!(text.contains('\t'), "tab is legitimate whitespace");
    }

    /// Typography browsers emit into copied text is decoded, not left spelled out.
    #[test]
    fn common_typographic_entities_are_decoded() {
        let raw = payload("a&mdash;b&hellip;c&ldquo;d&rdquo;", None);
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(text.contains('—'), "mdash: {text}");
        assert!(text.contains('…'), "hellip: {text}");
        assert!(text.contains('"'), "quotes: {text}");
    }

    #[test]
    fn keeps_paragraph_breaks_but_drops_script_and_style() {
        let raw = payload(
            "<p>第一段</p><script>alert(1)</script><p>第二段</p><style>p{color:red}</style>",
            None,
        );
        let text = fragment_from_cf_html(&raw).unwrap();
        assert!(text.contains("第一段"));
        assert!(text.contains("第二段"));
        assert!(!text.contains("alert"));
        assert!(!text.contains("color"));
    }

    #[test]
    fn multi_byte_selection_is_not_misaligned() {
        // The offsets are byte offsets; slicing by character would corrupt this.
        let raw = payload("中文选区内容", None);
        assert_eq!(fragment_from_cf_html(&raw).as_deref(), Some("中文选区内容"));
    }

    #[test]
    fn missing_or_impossible_offsets_yield_none() {
        assert_eq!(
            fragment_from_cf_html(b"Version:0.9\r\n<html>x</html>"),
            None
        );
        // Offsets past the end of the payload.
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"Version:0.9\r\nStartFragment:0000000900\r\nEndFragment:0000000999\r\n",
        );
        raw.extend_from_slice(b"<html></html>");
        assert_eq!(fragment_from_cf_html(&raw), None);
    }

    #[test]
    fn falls_back_to_the_html_region() {
        let html = "<html><body>fallback text</body></html>";
        let mut header = String::from("Version:0.9\r\n");
        let start = {
            // Header length is stable: two fixed-width numbers.
            let probe = format!(
                "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\n",
                0, 0
            );
            probe.len()
        };
        header.push_str(&format!("StartHTML:{start:010}\r\n"));
        header.push_str(&format!("EndHTML:{:010}\r\n", start + html.len()));
        let mut raw = header.into_bytes();
        raw.extend_from_slice(html.as_bytes());
        assert_eq!(
            fragment_from_cf_html(&raw).as_deref(),
            Some("fallback text")
        );
    }
}
