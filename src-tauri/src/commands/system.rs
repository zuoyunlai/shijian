use super::*;

/// Resets the auto-lock idle timer whenever the user interacts with the panel.
#[tauri::command]
pub fn touch_activity(state: State<'_, AppState>) {
    crate::touch_activity(&state);
}

/// 待办到期提醒：弹一条系统通知，并记住它指向哪条便签。
///
/// The reminder rules live in the frontend (`todos.ts` parses the optional
/// `@YYYY-MM-DD` suffix and decides what may be quoted); this only draws the
/// toast and keeps the note path, so a click can open the note. Errors are
/// returned instead of ignored: a toast that never appeared must not be
/// recorded as "already reminded".
#[tauri::command]
pub fn notify_due_todo(
    app: tauri::AppHandle,
    rel_path: String,
    title: String,
    body: String,
) -> Result<(), String> {
    show_note_toast(&app, rel_path, title, body, "due-todo-open")
}

/// 手机剪藏系统通知：面板收起时提示收到新便签，点击后打开对应便签。
#[tauri::command]
pub fn notify_lan_capture(
    app: tauri::AppHandle,
    rel_path: String,
    title: String,
    body: String,
) -> Result<(), String> {
    show_note_toast(&app, rel_path, title, body, "lan-capture-open")
}

/// Called by the frontend when the editor could not be flushed on quit: keep
/// the process alive so the user can retry the save instead of losing edits.
#[tauri::command]
pub fn cancel_quit(state: State<'_, AppState>) {
    state
        .quit_cancelled
        .store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Called by the frontend once unsaved editor edits have flushed after a tray
/// `quit-requested` event.
#[tauri::command]
pub fn finish_quit(app: tauri::AppHandle) {
    // Close the LAN page first: the port is an outward-facing surface, and the
    // process is about to disappear.
    crate::stop_lan_capture(&app);
    // Stop the foreground tracker before the process goes away: its thread is
    // parked in a message loop, and WM_QUIT lets it unhook the WinEvent hook.
    crate::capture::stop_tracker();
    app.exit(0);
}
