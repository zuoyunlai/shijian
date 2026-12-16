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

/// 单次读取 CF_HTML 允许的最大字节数。整页复制的 payload 可达数十 MB，直接
/// `get_clipboard` 会在 UI 线程无界分配；超过此限直接放弃，让调用方回退纯文本。
#[cfg(windows)]
const CF_HTML_PAYLOAD_LIMIT: usize = 4 * 1024 * 1024;

/// 读取 CF_HTML 原始字节：先查句柄大小再分配，超大 payload 直接返回 None（V12）。
#[cfg(windows)]
fn read_cf_html_raw() -> Option<Vec<u8>> {
    let code = clipboard_win::register_format("HTML Format")?.get();
    let mut size: Option<std::num::NonZeroUsize> = None;
    let _ = clipboard_win::with_clipboard(|| {
        size = clipboard_win::size(code);
    });
    if let Some(sz) = size
        && sz.get() > CF_HTML_PAYLOAD_LIMIT
    {
        return None;
    }
    clipboard_win::get_clipboard(clipboard_win::formats::RawData(code)).ok()
}

/// Reads the `HTML Format` clipboard payload and extracts its `SourceURL:`.
/// Missing or malformed clipboard data yields `None` so the note still saves.
#[cfg(windows)]
pub fn read_clipboard_source() -> Option<String> {
    let data = read_cf_html_raw()?;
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
    let data = read_cf_html_raw()?;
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
