//! The quick-lookup window: one keystroke away from any note.
//!
//! It is a **finder**, not an editor: a single search field, results grouped
//! by how recently they were used, and two actions — copy the body, or open
//! the note in the work window. Nothing is edited here, so the window never
//! holds unsaved state and never has to ask about losing it.
//!
//! Geometry: 620×440, centered on the monitor the **panel** is on (the user
//! is looking at that one), always on top, no decorations, not in the taskbar.
//! Losing focus hides it — a floating panel that stays behind other windows
//! is just clutter.
//!
//! The window is a singleton: the hotkey toggles it, and it is created on
//! first use.

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder,
};

/// Label of the lookup window; the singleton is found by it.
pub const LABEL: &str = "lookup";

/// Width of the lookup window, in logical pixels.
const WIDTH: u32 = 620;
/// Height of the lookup window, in logical pixels.
const HEIGHT: u32 = 440;

/// Show the lookup window, or hide it if it is already open.
pub fn toggle(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.hide();
        return Ok(());
    }
    open(app)
}

/// Open the lookup window.
fn open(app: &AppHandle) -> Result<(), String> {
    let monitor = app
        .get_webview_window("main")
        .and_then(|panel| panel.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())
        .ok_or_else(|| "找不到侧板所在的显示器".to_string())?;
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let width = (f64::from(WIDTH) * scale).round().max(1.0) as u32;
    let height = (f64::from(HEIGHT) * scale).round().max(1.0) as u32;
    // Centred on the panel's monitor, and never larger than the work area.
    let width = width.min(area.size.width);
    let height = height.min(area.size.height);
    let x = area.position.x + (area.size.width.saturating_sub(width) / 2) as i32;
    let y = area.position.y + (area.size.height.saturating_sub(height) / 2) as i32;

    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("拾笺")
        .inner_size(f64::from(width) / scale, f64::from(height) / scale)
        .decorations(false)
        .resizable(false)
        .skip_taskbar(true)
        // It is a finder, not a place to work: it stays above other windows
        // so the user can dismiss it and get back to what they were doing.
        .always_on_top(true)
        .shadow(true)
        .visible(false)
        .focused(true)
        .build()
        .map_err(|err| err.to_string())?;

    // 建窗成功后再定位并显示：定位失败就销毁它，不留一个看不见的窗口。
    let placed = (|| -> Result<(), String> {
        window
            .set_position(PhysicalPosition::new(x, y))
            .map_err(|err| err.to_string())?;
        window
            .set_size(PhysicalSize::new(width, height))
            .map_err(|err| err.to_string())?;
        window.show().map_err(|err| err.to_string())?;
        Ok(())
    })();
    if let Err(err) = placed {
        let _ = window.destroy();
        return Err(err);
    }
    let _ = window.set_focus();
    // The window starts with an empty field; the frontend focuses it on mount.
    let _ = window.emit("lookup-opened", ());
    Ok(())
}

/// Close the lookup window.
pub fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.destroy();
    }
}

/// Hide the lookup window when it loses focus.
///
/// The exception is the work window: opening a note from the finder puts the
/// focus there, and hiding the finder then would be wrong — the user is still
/// in the same flow.
pub fn on_focus_lost(app: &AppHandle) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    if crate::work::is_open(app) {
        return;
    }
    let _ = window.hide();
}
