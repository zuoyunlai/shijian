//! 查找窗的命令层。
//!
//! 窗口本身在 [`crate::lookup`]；这里只把「打开 / 关闭」暴露给前端与热键。

/// 打开或关闭查找窗（热键与托盘都走这一个入口）。
#[tauri::command]
pub fn toggle_lookup(app: tauri::AppHandle) -> Result<(), String> {
    crate::lookup::toggle(&app)
}

/// 关闭查找窗（Esc）。
#[tauri::command]
pub fn close_lookup(app: tauri::AppHandle) {
    crate::lookup::close(&app);
}
