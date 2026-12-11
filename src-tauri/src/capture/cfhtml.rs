//! Parser for the `SourceURL:` line of a Windows `HTML Format` clipboard
//! payload (CF_HTML). The header is what carries the page a copied fragment
//! came from; the HTML fragment itself does not.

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

#[cfg(test)]
mod tests {
    use super::*;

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
        late.extend(std::iter::repeat(b'x').take(5000));
        late.extend_from_slice(b"SourceURL:https://late.com\r\n");
        assert_eq!(source_url_from_cf_html(&late), None); // 超过 4096 字节不认
    }

    #[test]
    fn rejects_non_http_values() {
        assert_eq!(source_url_from_cf_html(b"SourceURL:file:///C:/x"), None);
        assert_eq!(source_url_from_cf_html(b"SourceURL: \r\n"), None);
    }
}
