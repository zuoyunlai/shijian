/// Whether `id` is safe to use as a single path component under
/// `attachments/`: non-empty, at most 64 chars, ASCII alphanumeric/`_`/`-`.
/// The charset rejects `.`, `..`, separators and drive prefixes, so a
/// hand-edited or synced front-matter `id` can never escape the store.
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// Windows reserved device basenames (case-insensitive, with or without extension).
fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Whether `name` is safe as a single file name inside a store subdirectory.
/// Rejects empty names, `.`/`..`, path/drive/stream separators, control chars,
/// trailing dots/spaces (which Win32 normalizes away), and Windows device names.
pub(crate) fn is_safe_single_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.ends_with('.')
        && !name.ends_with(' ')
        && !name
            .chars()
            .any(|ch| matches!(ch, '/' | '\\' | ':' | '\0') || ch.is_control())
        && !is_windows_reserved_name(name)
}

pub(crate) fn is_safe_attachment_name(name: &str) -> bool {
    is_safe_single_name(name)
}

pub(crate) fn is_safe_note_filename(name: &str) -> bool {
    is_safe_single_name(name) && name.len() > 3 && name.ends_with(".md")
}
