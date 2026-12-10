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
    state.core.lock().unwrap().create(body).map_err(to_message)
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
pub fn save_settings(state: State<'_, AppState>, settings: AppSettings) -> Result<(), String> {
    settings::save(&settings::settings_path(), &settings).map_err(|err| err.to_string())?;
    *state.settings.lock().unwrap() = settings;
    Ok(())
}
