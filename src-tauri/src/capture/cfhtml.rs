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
    let html = String::from_utf8_lossy(&raw[start..end]);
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

    while i < chars.len() {
        if chars[i] == '<' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '>' {
                j += 1;
            }
            let tag: String = chars[i + 1..j.min(chars.len())].iter().collect();
            let closing = tag.starts_with('/');
            let name: String = tag
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();

            match name.as_str() {
                "script" | "style" | "head" => {
                    if closing {
                        suppress = suppress.saturating_sub(1);
                    } else {
                        suppress += 1;
                    }
                }
                "br" | "p" | "div" | "li" | "tr" | "blockquote" | "pre" | "h1" | "h2" | "h3"
                | "h4" | "h5" | "h6"
                    if suppress == 0 =>
                {
                    out.push('\n');
                }
                _ => {}
            }
            i = j + 1;
            continue;
        }
        if suppress == 0 {
            out.push(chars[i]);
        }
        i += 1;
    }

    decode_entities(&out)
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
                _ => {
                    if let Some(hex) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        dec.parse::<u32>().ok().and_then(char::from_u32)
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

/// Trims each line, drops leading/trailing blank lines, and collapses runs of
/// blank lines. A copied paragraph should read like the paragraph, not like the
/// markup it came from.
fn tidy(text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() && lines.last().is_none_or(|last| last.is_empty()) {
            continue;
        }
        lines.push(trimmed);
    }
    while lines.last() == Some(&"") {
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
