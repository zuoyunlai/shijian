// Thin Tauri command wrappers: lock the app state, delegate to `Core`, and
// surface errors to the frontend as strings.

use tauri::State;

use crate::AppState;
use crate::core::{NotePatch, NoteRecord, SaveResult, TrashEntryDto};
use crate::index::DuplicateGroup;
use crate::settings::{self, AppSettings};

fn to_message(err: anyhow::Error) -> String {
    err.to_string()
}

#[tauri::command]
pub fn list_notes(state: State<'_, AppState>) -> Vec<NoteRecord> {
    state.core.lock().unwrap().list()
}

#[tauri::command]
pub fn create_note(state: State<'_, AppState>, body: Option<String>) -> Result<NoteRecord, String> {
    // Capture the source before the note exists so the foreground window that
    // was active a moment ago (the browser) still comes back as fresh.
    let source = if state.settings.lock().unwrap().capture_source {
        crate::capture::recent_context(std::time::Duration::from_secs(300)).map(|context| {
            crate::core::CapturedSource {
                title: context.title,
                app: context.app,
            }
        })
    } else {
        None
    };
    state
        .core
        .lock()
        .unwrap()
        .create(body, source)
        .map_err(to_message)
}

/// The `SourceURL:` of the current clipboard's `HTML Format` payload, if any.
/// Returns `None` when source capture is disabled.
#[tauri::command]
pub fn clipboard_source(state: State<'_, AppState>) -> Option<String> {
    if !state.settings.lock().unwrap().capture_source {
        return None;
    }
    crate::capture::read_clipboard_source()
}

#[tauri::command]
pub fn get_note(state: State<'_, AppState>, rel_path: String) -> Result<NoteRecord, String> {
    state
        .core
        .lock()
        .unwrap()
        .get(&rel_path)
        .map_err(to_message)
}

#[tauri::command]
pub fn save_note(
    state: State<'_, AppState>,
    rel_path: String,
    patch: NotePatch,
) -> Result<SaveResult, String> {
    state
        .core
        .lock()
        .unwrap()
        .save(&rel_path, patch)
        .map_err(to_message)
}

#[tauri::command]
pub fn save_pasted_image(
    state: State<'_, AppState>,
    rel_path: String,
    data: Vec<u8>,
    ext: String,
) -> Result<String, String> {
    state
        .core
        .lock()
        .unwrap()
        .save_image(&rel_path, data, &ext)
        .map_err(to_message)
}

#[tauri::command]
pub fn ack_duplicate(state: State<'_, AppState>, rel_path: String) {
    state.core.lock().unwrap().ack(&rel_path);
}

#[tauri::command]
pub fn delete_note(state: State<'_, AppState>, rel_path: String) -> Result<(), String> {
    state
        .core
        .lock()
        .unwrap()
        .delete(&rel_path)
        .map_err(to_message)
}

#[tauri::command]
pub fn list_trash(state: State<'_, AppState>) -> Vec<TrashEntryDto> {
    state.core.lock().unwrap().list_trash()
}

#[tauri::command]
pub fn restore_note(state: State<'_, AppState>, trash_name: String) -> Result<NoteRecord, String> {
    state
        .core
        .lock()
        .unwrap()
        .restore(&trash_name)
        .map_err(to_message)
}

#[tauri::command]
pub fn purge_trash_entry(state: State<'_, AppState>, trash_name: String) -> Result<(), String> {
    state
        .core
        .lock()
        .unwrap()
        .purge_entry(&trash_name)
        .map_err(to_message)
}

#[tauri::command]
pub fn search_notes(state: State<'_, AppState>, query: String) -> Vec<NoteRecord> {
    state.core.lock().unwrap().search(&query)
}

#[tauri::command]
pub fn duplicate_groups(state: State<'_, AppState>) -> Vec<DuplicateGroup> {
    state.core.lock().unwrap().duplicates()
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
pub fn save_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<(), String> {
    let old = state.settings.lock().unwrap().clone();

    let hotkey_changed = settings.hotkey != old.hotkey;
    if hotkey_changed {
        if !crate::hotkey::validate_shortcut(&settings.hotkey) {
            return Err("热键格式无效：需包含修饰键（Ctrl/Alt/Shift/Super）和至少一个按键".into());
        }
        // Register the new combination first: if it is invalid or taken, the
        // old registration keeps working and the stored value is untouched.
        crate::hotkey::register(&app, &settings.hotkey)?;
    }

    let autostart_changed = settings.autostart != old.autostart;
    if autostart_changed && let Err(err) = crate::set_autostart(&app, settings.autostart) {
        if hotkey_changed {
            crate::hotkey::unregister(&app, &settings.hotkey);
        }
        return Err(err);
    }

    if let Err(err) = settings::save(&settings::settings_path(), &settings) {
        if hotkey_changed {
            crate::hotkey::unregister(&app, &settings.hotkey);
        }
        if autostart_changed {
            let _ = crate::set_autostart(&app, old.autostart);
        }
        return Err(err.to_string());
    }

    if hotkey_changed {
        crate::hotkey::unregister(&app, &old.hotkey);
    }
    if autostart_changed {
        crate::set_autostart_checked(&app, settings.autostart);
    }
    *state.settings.lock().unwrap() = settings;
    Ok(())
}
