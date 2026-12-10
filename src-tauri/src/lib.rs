mod classify;
mod commands;
mod core;
mod dedup;
mod index;
mod note;
mod settings;
mod store;

use std::path::PathBuf;
use std::sync::Mutex;

use core::Core;
use settings::AppSettings;
use tauri::Manager;

/// Shared application state: settings, the core service, and the data root
/// (kept separately so directory migration can swap it in a later task).
pub struct AppState {
    pub settings: Mutex<AppSettings>,
    pub core: Mutex<Core>,
    pub root: Mutex<PathBuf>,
}

/// The data directory from settings, falling back to `Documents/StickyNotes`.
fn data_root(settings: &AppSettings) -> PathBuf {
    match settings
        .data_dir
        .as_deref()
        .filter(|dir| !dir.trim().is_empty())
    {
        Some(dir) => PathBuf::from(dir),
        None => dirs::document_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("StickyNotes"),
    }
}

/// `%APPDATA%/suishouji/index.sqlite` (via `dirs::config_dir()`).
fn index_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("suishouji")
        .join("index.sqlite")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let settings = settings::load(&settings::settings_path());
            let root = data_root(&settings);
            std::fs::create_dir_all(&root)?;
            let core = Core::open(&root, &index_path()).map_err(|err| err.to_string())?;
            app.manage(AppState {
                settings: Mutex::new(settings),
                core: Mutex::new(core),
                root: Mutex::new(root),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_notes,
            commands::create_note,
            commands::get_note,
            commands::save_note,
            commands::ack_duplicate,
            commands::delete_note,
            commands::list_trash,
            commands::restore_note,
            commands::purge_trash_entry,
            commands::search_notes,
            commands::duplicate_groups,
            commands::get_settings,
            commands::save_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
