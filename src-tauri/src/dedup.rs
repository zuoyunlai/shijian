use std::fmt::Write as _;
use std::sync::OnceLock;

use regex::Regex;
use sha2::{Digest, Sha256};

/// Markdown image marker, e.g. `![图片](attachments/x/img-1.png)`.
fn image_marker() -> &'static Regex {
    static IMAGE: OnceLock<Regex> = OnceLock::new();
    IMAGE.get_or_init(|| Regex::new(r"!\[[^\]]*\]\([^)]*\)").expect("image regex is valid"))
}

/// Removes markdown image markers, then collapses every whitespace run to a
/// single space. Two notes whose bodies differ only in images or layout map to
/// the same string, which is what duplicate detection hashes.
pub fn normalize_body(body: &str) -> String {
    let stripped = image_marker().replace_all(body, "");
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lowercase hex SHA-256 of the normalized body.
pub fn content_hash(body: &str) -> String {
    let digest = Sha256::digest(normalize_body(body).as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        write!(hex, "{byte:02x}").expect("writing to a String is infallible");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_ignores_images_and_whitespace() {
        assert_eq!(normalize_body("  a ![图片](attachments/x/img-1.png)\n\n b  "), "a b");
    }

    #[test]
    fn hash_is_stable_and_distinct() {
        assert_eq!(content_hash("a b"), content_hash(" a\n b "));
        assert_ne!(content_hash("a b"), content_hash("a b2"));
    }
}
