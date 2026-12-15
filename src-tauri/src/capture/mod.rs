//! Capture the source of a pasted note: the foreground window that was active
//! when the note was created, and the `SourceURL:` embedded in the clipboard's
//! `HTML Format` payload.

#[cfg(any(windows, test))]
mod cfhtml;
mod foreground;
pub mod selection;

#[cfg(windows)]
pub use cfhtml::source_url_from_cf_html;
pub use foreground::{recent_context, set_capture_enabled, start_tracker, stop_tracker};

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

/// The selected fragment as plain text, plus its source URL when one exists.
///
/// This is a strictly offline operation: the fragment is already inside the
/// clipboard payload the user copied, so nothing is fetched from the network.
/// `None` means the payload carried no usable fragment and the caller should
/// fall back to plain clipboard text.
#[cfg(windows)]
pub fn read_clipboard_excerpt() -> Option<(String, Option<String>)> {
    let code = clipboard_win::register_format("HTML Format")?.get();
    let data: Vec<u8> = clipboard_win::get_clipboard(clipboard_win::formats::RawData(code)).ok()?;
    let text = cfhtml::fragment_from_cf_html(&data)?;
    let url = source_url_from_cf_html(&data);
    Some((text, url))
}

/// The clipboard's HTML payload cannot be read through the plugin on other
/// platforms, so there is no fragment to recover there.
#[cfg(not(windows))]
pub fn read_clipboard_excerpt() -> Option<(String, Option<String>)> {
    None
}
