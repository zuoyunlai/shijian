use super::*;

/// The `SourceURL:` of the current clipboard's `HTML Format` payload, if any.
/// Returns `None` when source capture is disabled.
#[tauri::command]
pub async fn clipboard_source(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Option<String> {
    if window.label() != "main" {
        return None;
    }
    // Reads the CF_HTML payload (up to 4 MiB) and scans it; keep that off the
    // main thread so a large copied page cannot freeze the panel.
    run_blocking(app, |state| {
        if !crate::lock(&state.settings).capture_source {
            return None;
        }
        crate::capture::read_clipboard_source()
    })
    .await
}

/// The plain text the user selected elsewhere, plus its source URL when known.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardExcerpt {
    pub text: String,
    pub url: Option<String>,
}

/// Reads the selected fragment out of the clipboard's HTML payload.
///
/// Strictly offline: the fragment is already in the payload the user copied,
/// so this never fetches the page. `None` means there was no usable fragment,
/// and the caller should fall back to the clipboard's plain text.
#[tauri::command]
pub async fn clipboard_excerpt(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Option<ClipboardExcerpt> {
    if window.label() != "main" {
        return None;
    }
    run_blocking(app, |state| {
        let (text, url) = crate::capture::read_clipboard_excerpt()?;
        // The URL is part of the "remember the source" feature, so it follows that
        // setting; the selected text itself is just what the user copied.
        let capture_source = crate::lock(&state.settings).capture_source;
        Some(ClipboardExcerpt {
            text,
            url: if capture_source { url } else { None },
        })
    })
    .await
}

/// Writes sensitive text to the clipboard and, when the setting is on, clears
/// it 30 seconds later if the content is still the text we wrote.
#[tauri::command]
pub fn copy_sensitive(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    text: String,
) -> Result<(), String> {
    require_main_or_lookup(&window)?;
    write_clipboard(&app, &text)?;
    // 审计记「复制过一次敏感内容」，不记内容本身。
    crate::audit::record("note.copy", None);

    let clear_enabled = crate::lock(&state.settings).clipboard_clear;
    if !clear_enabled || text.is_empty() {
        return Ok(());
    }

    std::thread::spawn(move || {
        use tauri_plugin_clipboard_manager::ClipboardExt;
        std::thread::sleep(CLIPBOARD_CLEAR_AFTER);
        let clipboard = app.clipboard();
        // On Windows the clipboard sequence number changes on every write by
        // any process. If it no longer matches, the user replaced the content
        // and we must leave it alone; if it still matches, the content is
        // still ours even when reading it back transiently fails.
        #[cfg(windows)]
        let initial_sequence = crate::clipboard::sequence_number();
        for attempt in 0..3 {
            #[cfg(windows)]
            if initial_sequence != 0 && crate::clipboard::sequence_number() != initial_sequence {
                return;
            }
            // On Err (clipboard briefly held open) fall through and retry.
            if let Ok(current) = clipboard.read_text() {
                if !crate::vault::timer::should_clear_clipboard(&text, &current) {
                    return;
                }
                if clipboard.clear().is_ok() {
                    return;
                }
            }
            if attempt < 2 {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
        // Last resort: on Windows, if the sequence is still the one we wrote,
        // clear conservatively even though read-back failed.
        #[cfg(windows)]
        if initial_sequence != 0 && crate::clipboard::sequence_number() == initial_sequence {
            let _ = clipboard.clear();
        }
    });
    Ok(())
}
