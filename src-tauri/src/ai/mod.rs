pub(crate) mod ann;
pub mod capability;
pub mod client;
pub mod commands;
pub mod config;
pub mod context;
pub mod embedding;
pub mod http;
pub mod kimi;
pub mod prompt;
pub mod rag;
pub mod scan;
pub mod semantic;
pub mod translate;
pub(crate) mod vector;

/// Note title used in prompts; blank or missing titles fall back to 未命名.
pub(crate) fn display_title(title: Option<&str>) -> &str {
    title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("未命名")
}

/// Whether an unencrypted note must not leave the device.
///
/// The explicit flag and the effective category are not enough: a user can
/// file a token under "note" with a category override, and that must not turn
/// the secret-protection gate off. The same local token rules used at capture
/// are applied to the body as the last check.
pub(crate) fn is_blocked_secret(record: &crate::core::NoteRecord) -> bool {
    !record.encrypted
        && (record.note.secret
            || record.category == "secret"
            || crate::classify::classify(&record.body) == crate::classify::Category::Secret)
}

/// The same rule for an index row (used by semantic indexing).
pub(crate) fn is_blocked_secret_indexed(indexed: &crate::index::IndexedNote) -> bool {
    !indexed.note.encrypted
        && (indexed.note.secret
            || indexed.category == "secret"
            || crate::classify::classify(&indexed.note.body) == crate::classify::Category::Secret)
}
