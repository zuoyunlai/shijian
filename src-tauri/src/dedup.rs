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

/// Lowercase hex SHA-256 of the normalized body. A body that normalizes to an
/// empty string (an image-only note) falls back to the raw body: otherwise it
/// would collide with empty notes and with every other image-only note.
pub fn content_hash(body: &str) -> String {
    let normalized = normalize_body(body);
    let source = if normalized.is_empty() {
        body
    } else {
        &normalized
    };
    let digest = Sha256::digest(source.as_bytes());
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
        assert_eq!(
            normalize_body("  a ![图片](attachments/x/img-1.png)\n\n b  "),
            "a b"
        );
    }

    #[test]
    fn hash_is_stable_and_distinct() {
        assert_eq!(content_hash("a b"), content_hash(" a\n b "));
        assert_ne!(content_hash("a b"), content_hash("a b2"));
    }

    #[test]
    fn image_only_notes_do_not_collide_with_empty_notes() {
        let image = "![图片](attachments/x/img-1.png)";
        assert_ne!(content_hash(image), content_hash(""));
        assert_ne!(
            content_hash(image),
            content_hash("![图片](attachments/x/img-2.png)")
        );
    }

    #[test]
    fn text_duplicates_still_ignore_images() {
        assert_eq!(
            content_hash("hello ![图片](attachments/x/img-1.png)"),
            content_hash("hello")
        );
    }
}
