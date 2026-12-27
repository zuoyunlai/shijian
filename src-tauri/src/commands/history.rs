use super::*;

/// Versions of one note, newest first.
#[tauri::command]
pub async fn note_history(
    app: tauri::AppHandle,
    rel_path: String,
) -> Result<Vec<NoteVersion>, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .note_history(&rel_path)
            .map_err(to_message)
    })
    .await
}

/// Text of one version, for read-only preview. An encrypted version reads as
/// locked (empty body) while the vault is locked.
#[tauri::command]
pub async fn note_history_read(
    app: tauri::AppHandle,
    rel_path: String,
    version: String,
) -> Result<NoteVersionContent, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .read_note_version(&rel_path, &version)
            .map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn note_history_delete(
    app: tauri::AppHandle,
    rel_path: String,
    version: String,
) -> Result<(), String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .delete_note_version(&rel_path, &version)
            .map_err(to_message)
    })
    .await
}

/// Deletes every version of one note; returns how many went.
#[tauri::command]
pub async fn note_history_clear(app: tauri::AppHandle, rel_path: String) -> Result<usize, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .clear_note_history(&rel_path)
            .map_err(to_message)
    })
    .await
}
