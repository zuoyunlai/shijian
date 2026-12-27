use super::*;

#[tauri::command]
pub async fn search_notes(app: tauri::AppHandle, query: String) -> Vec<NoteSummary> {
    run_blocking(app, move |state| {
        crate::lock(&state.core).search_summaries(&query)
    })
    .await
}

/// Resolves an Obsidian-style `[[target]]` link to the note path it names.
#[tauri::command]
pub async fn resolve_note_link(app: tauri::AppHandle, target: String) -> Option<String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core).resolve_wikilink(&target)
    })
    .await
}
