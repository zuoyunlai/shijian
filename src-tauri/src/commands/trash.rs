use super::*;

#[tauri::command]
pub async fn delete_note(app: tauri::AppHandle, rel_path: String) -> Result<(), String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .delete(&rel_path)
            .map_err(delete_error_message)
    })
    .await
}

#[tauri::command]
pub async fn list_trash(app: tauri::AppHandle) -> Vec<TrashEntryDto> {
    run_blocking(app, |state| crate::lock(&state.core).list_trash()).await
}

#[tauri::command]
pub async fn restore_note(app: tauri::AppHandle, trash_name: String) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .restore(&trash_name)
            .map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn purge_trash_entry(app: tauri::AppHandle, trash_name: String) -> Result<(), String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .purge_entry(&trash_name)
            .map_err(to_message)
    })
    .await
}
