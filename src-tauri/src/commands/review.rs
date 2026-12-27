use super::*;

/// 每日回顾：今天新增、未完成待办、沉睡便签，全部由本地规则聚合。
///
/// Returns lightweight rows (metadata plus one preview line), never full
/// bodies, and goes through the index instead of assuming the first page of
/// the list is the whole library.
#[tauri::command]
pub async fn review_digest(app: tauri::AppHandle) -> ReviewDigest {
    run_blocking(app, |state| crate::lock(&state.core).review_digest()).await
}

/// Records notes opened from the review so they are not offered as "old news"
/// again.
#[tauri::command]
pub async fn review_mark_opened(app: tauri::AppHandle, rel_paths: Vec<String>) {
    run_blocking(app, move |state| {
        crate::lock(&state.core).mark_review_opened(&rel_paths);
    })
    .await
}

/// Pushes one dormant note out of "旧事重提" for seven days (local only).
#[tauri::command]
pub async fn review_snooze(app: tauri::AppHandle, rel_path: String) {
    run_blocking(app, move |state| {
        crate::lock(&state.core).snooze_review_note(&rel_path);
    })
    .await
}
