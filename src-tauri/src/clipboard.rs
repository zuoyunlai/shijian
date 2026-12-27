//! Copying sensitive text to the system clipboard.
//!
//! The plain "write text to clipboard" path is not enough for a key vault:
//! Windows keeps a clipboard history (`Win+V`) and may sync it to the cloud,
//! so a token copied for thirty seconds can survive in a place the user never
//! clears. Windows offers three per-format flags for exactly this, and they
//! only work when they are written **in the same clipboard transaction** as
//! the text itself.
//!
//! - `CanIncludeInClipboardHistory` = 0 → not stored in `Win+V`
//! - `CanUploadToCloudClipboard` = 0 → not synced to the cloud clipboard
//! - `ExcludeClipboardContentFromMonitorProcessing` = 1 → not offered to
//!   clipboard-monitoring tools (password managers, clipboard readers)
//!
//! Only Windows has these flags; other platforms use their ordinary write.

use clipboard_win::formats::CF_UNICODETEXT;
use clipboard_win::raw;

/// Monotonic counter incremented by Windows whenever the clipboard content
/// changes. Used to tell "still our secret" from "the user copied something
/// else" without relying on a possibly-failing read.
pub fn sequence_number() -> u32 {
    // SAFETY: GetClipboardSequenceNumber takes no arguments and cannot fail.
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// `CanIncludeInClipboardHistory`: 0 = keep out of the clipboard history.
const CAN_INCLUDE_IN_HISTORY: &str = "CanIncludeInClipboardHistory";
/// `CanUploadToCloudClipboard`: 0 = keep out of the cloud clipboard.
const CAN_UPLOAD_TO_CLOUD: &str = "CanUploadToCloudClipboard";
/// `ExcludeClipboardContentFromMonitorProcessing`: 1 = keep out of
/// clipboard monitors.
const EXCLUDE_FROM_MONITOR: &str = "ExcludeClipboardContentFromMonitorProcessing";

/// Writes `text` and the three privacy flags in one clipboard transaction.
///
/// The flags are a bonus: a platform or clipboard that does not know them
/// still receives the text, because refusing to copy would be worse than
/// copying without the extra protection.
pub fn write_sensitive(text: &str) -> Result<(), String> {
    let mut failure: Option<String> = None;
    clipboard_win::with_clipboard(|| {
        // The text itself: written first, and it empties the clipboard.
        let mut encoded = text.encode_utf16().collect::<Vec<u16>>();
        encoded.push(0);
        // SAFETY: `encoded` is a live, NUL-terminated Vec<u16>; the byte view
        // covers exactly its elements and is only borrowed for this call.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                encoded.as_ptr() as *const u8,
                encoded.len() * std::mem::size_of::<u16>(),
            )
        };
        if let Err(err) = raw::set(CF_UNICODETEXT, bytes) {
            failure = Some(format!("写入剪贴板失败：{err}"));
            return;
        }

        // The flags: written without clearing, so the text stays.
        for (name, value) in [
            (CAN_INCLUDE_IN_HISTORY, 0u32),
            (CAN_UPLOAD_TO_CLOUD, 0u32),
            (EXCLUDE_FROM_MONITOR, 1u32),
        ] {
            let Some(code) = clipboard_win::register_format(name) else {
                // A platform without the format still gets the text; the
                // flag is an extra, not a requirement.
                continue;
            };
            let _ = raw::set_without_clear(code.get(), &value.to_le_bytes());
        }
    })
    .map_err(|err| format!("写入剪贴板失败：{err}"))?;
    match failure {
        Some(message) => Err(message),
        None => Ok(()),
    }
}
