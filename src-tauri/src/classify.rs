use std::sync::OnceLock;

use regex::Regex;

use crate::secret_guard;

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
    // 精确形状识别（PEM / JWT / Bearer / 带标签赋值 / 高熵整串）。
    //
    // 这一层**叠加**在上面的宽松规则之上，不是替换：上面那条「整行随机串」
    // 抓的是没有固定前缀的裸密钥，这条抓的是有形状但被上面的正则漏掉的
    // 形态（私钥块、JWT、Bearer、`password: xxx`）。
    if secret_guard::detect(body).is_some() {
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

    #[test]
    fn precise_shapes_are_secrets_too() {
        // 上面那条宽松规则抓不到的几类形状，这里必须判成密钥：
        // 它们是拾笺实际会遇到的形态（私钥块、JWT、Bearer、赋值式）。
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\n\
                   MIIBOgIBAAJBAKj34GkxFhD90vcNLYLInFEX6Ppy1tPf9Cnzj4p4WGeKLs1Pt8Qu\n\
                   -----END OPENSSH PRIVATE KEY-----";
        assert!(matches!(classify(pem), Category::Secret));
        assert!(matches!(
            classify(
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIn0dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
            ),
            Category::Secret
        ));
        assert!(matches!(
            classify("password: hunter2fixture"),
            Category::Secret
        ));
        assert!(matches!(classify("密码：j8Kd92pzQa"), Category::Secret));
    }

    #[test]
    fn ordinary_text_stays_a_note() {
        // 精确形状这一层不能把普通句子吃掉：中文笔记、占位符、
        // 引用变量、URL 都不是凭据。
        for text in [
            "今天想到一个点子：做一个便签侧板",
            "密码：我的生日",
            "口令：不要告诉别人",
            "max_tokens: 4096",
            "api_key = \"xxxxxxxxxxxxxxxx\"",
            "token_url=https://auth.example.test/oauth/token",
            "普通的一段中文笔记，里面没有任何密钥。",
        ] {
            assert!(
                matches!(classify(text), Category::Note),
                "false positive: {text}"
            );
        }
    }
}
