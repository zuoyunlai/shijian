//! Capture the source of a pasted note: the foreground window that was active
//! when the note was created, and the `SourceURL:` embedded in the clipboard's
//! `HTML Format` payload.

mod cfhtml;
mod foreground;

pub use cfhtml::source_url_from_cf_html;
pub use foreground::{recent_context, set_capture_enabled, start_tracker};

/// Reads the `HTML Format` clipboard payload and extracts its `SourceURL:`.
/// Missing or malformed clipboard data yields `None` so the note still saves.
#[cfg(windows)]
pub fn read_clipboard_source() -> Option<String> {
    let code = clipboard_win::register_format("HTML Format")?.get();
    let data: Vec<u8> = clipboard_win::get_clipboard(clipboard_win::formats::RawData(code)).ok()?;
    source_url_from_cf_html(&data)
}

/// The clipboard-source format is Windows-specific for now; other platforms
/// simply have no captured URL.
#[cfg(not(windows))]
pub fn read_clipboard_source() -> Option<String> {
    None
}
