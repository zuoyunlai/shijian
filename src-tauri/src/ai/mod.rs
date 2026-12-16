pub(crate) mod ann;
pub mod capability;
pub mod client;
pub mod commands;
pub mod config;
pub mod context;
pub mod embedding;
pub mod http;
pub mod kimi;
pub mod policy;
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
