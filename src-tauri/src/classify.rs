use std::sync::OnceLock;

use regex::Regex;

/// Local, content-based category assigned to a note on capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Secret,
    Link,
    Note,
}

impl Category {
    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Secret => "secret",
            Category::Link => "link",
            Category::Note => "note",
        }
    }
}

/// Known token shapes (GitHub, OpenAI/OpenRouter, AWS, npm, Slack).
fn token_pattern() -> &'static Regex {
    static TOKENS: OnceLock<Regex> = OnceLock::new();
    TOKENS.get_or_init(|| {
        Regex::new(
            r"(?i)(ghp_[A-Za-z0-9]{20,}|gh[ousr]_[A-Za-z0-9]{20,}|sk-[A-Za-z0-9_-]{16,}|AKIA[0-9A-Z]{16}|npm_[A-Za-z0-9]{20,}|xox[baprs]-)",
        )
        .expect("token regex is valid")
    })
}

/// A whole line that looks like random key material: 32+ chars of base64ish text.
fn random_line_pattern() -> &'static Regex {
    static RANDOM: OnceLock<Regex> = OnceLock::new();
    RANDOM
        .get_or_init(|| Regex::new(r"^[A-Za-z0-9+/=_-]{32,}$").expect("random-line regex is valid"))
}

/// A canonical UUID: the same length/classes as a key but not key material.
fn uuid_pattern() -> &'static Regex {
    static UUID: OnceLock<Regex> = OnceLock::new();
    UUID.get_or_init(|| {
        Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
            .expect("uuid regex is valid")
    })
}

/// Rejects degenerate repeated lines (e.g. `========` or `xxxxxxxx`) while
/// keeping real high-entropy keys/tokens/base64 strings.
fn looks_like_random_line(line: &str) -> bool {
    if !random_line_pattern().is_match(line) {
        return false;
    }
    // A bare UUID looks random by character classes but is an identifier, not
    // a credential. Treating it as a secret kept ordinary notes out of AI and
    // semantic search.
    if uuid_pattern().is_match(line) {
        return false;
    }
    let mut classes = 0u8;
    if line.bytes().any(|b| b.is_ascii_lowercase()) {
        classes |= 1;
    }
    if line.bytes().any(|b| b.is_ascii_uppercase()) {
        classes |= 2;
    }
    if line.bytes().any(|b| b.is_ascii_digit()) {
        classes |= 4;
    }
    if line
        .bytes()
        .any(|b| matches!(b, b'+' | b'/' | b'=' | b'_' | b'-'))
    {
        classes |= 8;
    }
    classes.count_ones() >= 2
}

/// The trimmed body is nothing but one URL.
fn bare_url_pattern() -> &'static Regex {
    static URL: OnceLock<Regex> = OnceLock::new();
    URL.get_or_init(|| Regex::new(r"^https?://\S+$").expect("url regex is valid"))
}

/// Classifies a note body using fixed local rules, in priority order:
/// bare URL → `Link`; embedded token or a 32+ char random-looking line →
/// `Secret`; otherwise `Note`.
pub fn classify(body: &str) -> Category {
    let trimmed = body.trim();
    if bare_url_pattern().is_match(trimmed) {
        return Category::Link;
    }
    if token_pattern().is_match(body) {
        return Category::Secret;
    }
    if body.lines().any(|line| looks_like_random_line(line.trim())) {
        return Category::Secret;
    }
    Category::Note
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_tokens() {
        assert!(matches!(
            classify("ghp_abcdefghijklmnopqrstuvwx1234567890"),
            Category::Secret
        ));
        assert!(matches!(
            classify("sk-or-v1-abcdefghijklmnop1234"),
            Category::Secret
        ));
        assert!(matches!(
            classify("npm_abcdefghijklmnopqrstuvwx"),
            Category::Secret
        ));
        assert!(matches!(
            classify("abcDEF012+/xyzABCDEF0123456789abcDEF01"),
            Category::Secret
        )); // 32+ 随机串
    }

    #[test]
    fn links_and_notes() {
        assert!(matches!(
            classify("https://cocodot.co/api/ai/v1"),
            Category::Link
        ));
        assert!(matches!(
            classify("今天想到一个点子：做一个便签侧板"),
            Category::Note
        ));
        assert!(matches!(
            classify("看这个 https://example.com 挺好"),
            Category::Note
        )); // 混文本
    }

    #[test]
    fn a_bare_uuid_is_an_identifier_not_a_secret() {
        assert!(matches!(
            classify("95153146-46d7-425e-938e-64672b064ea7"),
            Category::Note
        ));
    }
}
