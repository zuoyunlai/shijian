//! The centered work window: the side panel's editor, temporarily enlarged.
//!
//! One window, one note, one instance. It is a second **container** for the
//! same note, not a second product: the frontend opens it for a note that is
//! already open in the panel, it saves through the same commands, and closing
//! it returns the user to the panel with the caret where they left it.
//!
//! Geometry comes from the work area of the monitor the **panel** is on (not
//! the primary one), is sized to ~65% of it and centered, and is remembered in
//! the local config directory — a window size is not note content and must
//! never travel inside a note file.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window,
};

use crate::AppState;
use crate::window::Rect;

/// Label of the work window; the singleton is found by it.
pub const LABEL: &str = "work";

/// Share of the monitor's work area, in basis points: 65%. The spec asks for
/// roughly 60–70% — wide enough to write in, still recognisably a window.
const SHARE_BPS: u64 = 6_500;
/// Smallest size that still fits two panes, in logical pixels.
const MIN_WIDTH: u32 = 520;
const MIN_HEIGHT: u32 = 380;
/// A drag fires hundreds of move/resize events; the file is written at most
/// once per gap, and once more when the window closes.
const SAVE_GAP: Duration = Duration::from_millis(600);

/// Remembered window rectangle, in logical pixels relative to the work area's
/// top-left corner. `width == 0` means "never saved".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
}

/// The work window rectangle in physical pixels.
///
/// Without a saved rectangle the window takes `SHARE_BPS` of `work` and is
/// centered; a saved one is honoured but clamped into the work area, so a
/// window remembered on a bigger (or disconnected) monitor still lands fully
/// on screen.
pub fn work_rect(work: Rect, saved: Option<Geometry>, scale: f64) -> Rect {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let saved = saved.filter(|g| g.width > 0 && g.height > 0);
    let min_w = (f64::from(MIN_WIDTH) * scale).round().max(1.0) as u32;
    let min_h = (f64::from(MIN_HEIGHT) * scale).round().max(1.0) as u32;

    let (mut w, mut h) = match saved {
        Some(g) => (
            (f64::from(g.width) * scale).round().max(1.0) as u32,
            (f64::from(g.height) * scale).round().max(1.0) as u32,
        ),
        None => (
            (u64::from(work.w) * SHARE_BPS / 10_000).max(1) as u32,
            (u64::from(work.h) * SHARE_BPS / 10_000).max(1) as u32,
        ),
    };
    w = w.clamp(min_w.min(work.w).max(1), work.w.max(1));
    h = h.clamp(min_h.min(work.h).max(1), work.h.max(1));

    let (x, y) = match saved {
        Some(g) => (
            work.x + (f64::from(g.left) * scale).round() as i32,
            work.y + (f64::from(g.top) * scale).round() as i32,
        ),
        None => (
            work.x + work.w.saturating_sub(w) as i32 / 2,
            work.y + work.h.saturating_sub(h) as i32 / 2,
        ),
    };
    let max_x = work.x + work.w.saturating_sub(w) as i32;
    let max_y = work.y + work.h.saturating_sub(h) as i32;
    Rect {
        x: x.clamp(work.x, max_x.max(work.x)),
        y: y.clamp(work.y, max_y.max(work.y)),
        w,
        h,
    }
}

/// `%APPDATA%/suishouji/work-window.json`: window state, never note content.
pub fn geometry_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("suishouji")
        .join("work-window.json")
}

fn load_geometry() -> Option<Geometry> {
    let text = std::fs::read_to_string(geometry_path()).ok()?;
    serde_json::from_str::<Geometry>(&text).ok()
}

fn save_geometry(geometry: &Geometry) {
    let Ok(text) = serde_json::to_string_pretty(geometry) else {
        return;
    };
    if let Err(err) = crate::fsutil::atomic_write(&geometry_path(), text.as_bytes()) {
        // Advisory: failing to remember a window size must never stop the user.
        eprintln!("保存工作窗位置失败：{err}");
    }
}

/// Whether a work window is currently open.
pub fn is_open(app: &AppHandle) -> bool {
    app.get_webview_window(LABEL).is_some()
}

/// Open the work window for `rel_path`, or focus the open one and retarget it.
///
/// The note the window holds is recorded here rather than in either webview:
/// the panel and the window have separate stores, and the "one note, one
/// editing surface" rule is decided at this single entry point.
fn open(panel: &WebviewWindow, rel_path: &str) -> Result<(), String> {
    let app = panel.app_handle();

    if let Some(existing) = app.get_webview_window(LABEL) {
        // Same singleton, another note: the window flushes its own buffer
        // before it swaps, so nothing typed there is dropped. 这条路径没有后续
        // 可失败步骤，提交 work_note 与取消置顶是安全的。
        {
            let state = app.state::<AppState>();
            *crate::lock(&state.work_note) = Some(rel_path.to_owned());
        }
        let _ = panel.set_always_on_top(false);
        let _ = existing.emit("work-note-changed", rel_path);
        let _ = existing.show();
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        return Ok(());
    }

    // The panel's monitor, not the primary one: on a multi-screen desk the
    // window must open where the user is looking.
    let monitor = panel
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())
        .ok_or_else(|| "找不到侧板所在的显示器".to_string())?;
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let rect = work_rect(
        Rect {
            x: area.position.x,
            y: area.position.y,
            w: area.size.width,
            h: area.size.height,
        },
        load_geometry(),
        scale,
    );

    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("拾笺")
        .inner_size(f64::from(rect.w) / scale, f64::from(rect.h) / scale)
        .min_inner_size(f64::from(MIN_WIDTH), f64::from(MIN_HEIGHT))
        // Frameless like the panel; the frontend owns the drag strip and the
        // corner grip, so the window keeps the app's edge instead of an OS
        // title bar.
        .decorations(false)
        .resizable(true)
        // Not pinned above other apps: it is a place to write, not a widget.
        .always_on_top(false)
        .shadow(true)
        .visible(false)
        .focused(true)
        .build()
        .map_err(|err| err.to_string())?;

    // 建窗成功后再做定位/显示。任一步失败都销毁已建的窗口并返回错误——此时
    // work_note 尚未提交、侧板置顶也未取消，无需恢复，不会留下不一致状态。
    let placed = (|| -> Result<(), String> {
        window
            .set_position(PhysicalPosition::new(rect.x, rect.y))
            .map_err(|err| err.to_string())?;
        window
            .set_size(PhysicalSize::new(rect.w, rect.h))
            .map_err(|err| err.to_string())?;
        window.show().map_err(|err| err.to_string())?;
        Ok(())
    })();
    if let Err(err) = placed {
        let _ = window.destroy();
        return Err(err);
    }
    let _ = window.set_focus();

    // 所有可失败步骤都成功了：现在才提交 work_note 与取消侧板置顶。这样显示器
    // 查询 / 建窗 / 定位 / 显示任一失败都不会留下「work_note 已置位但窗没开、
    // 侧板不再置顶」的状态（on_destroyed 也不会触发）。
    {
        let state = app.state::<AppState>();
        *crate::lock(&state.work_note) = Some(rel_path.to_owned());
    }
    // A topmost panel would sit on top of the window the user just opened.
    let _ = panel.set_always_on_top(false);

    // The window is built at a provisional place and then moved into position;
    // the move/resize events from that first placement are not a size the user
    // chose, so the remembered rectangle is reset to what was actually applied.
    {
        let state = app.state::<AppState>();
        *crate::lock(&state.work_geometry) = Some(Geometry {
            width: (f64::from(rect.w) / scale).round().max(1.0) as u32,
            height: (f64::from(rect.h) / scale).round().max(1.0) as u32,
            left: ((rect.x - area.position.x) as f64 / scale).round() as i32,
            top: ((rect.y - area.position.y) as f64 / scale).round() as i32,
        });
        *crate::lock(&state.work_geometry_saved_at) = None;
    }
    Ok(())
}

/// Close the window without asking the frontend again: callers flush first.
pub fn close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.destroy();
    }
}

/// Remember where the user put the window.
///
/// Called from every move/resize event; the file write is throttled, and the
/// latest rectangle is written once more when the window closes.
pub fn remember(window: &Window) {
    let Ok(scale) = window.scale_factor() else {
        return;
    };
    let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) else {
        return;
    };
    // A minimized window reports a zero-sized client area; that is not a size
    // the user chose, and remembering it would shrink the next window.
    if size.width == 0 || size.height == 0 || scale <= 0.0 {
        return;
    }
    let origin = window
        .current_monitor()
        .ok()
        .flatten()
        .map(|monitor| monitor.work_area().position)
        .unwrap_or(PhysicalPosition::new(0, 0));
    let geometry = Geometry {
        width: (f64::from(size.width) / scale).round().max(1.0) as u32,
        height: (f64::from(size.height) / scale).round().max(1.0) as u32,
        left: ((position.x - origin.x) as f64 / scale).round() as i32,
        top: ((position.y - origin.y) as f64 / scale).round() as i32,
    };
    let state = window.state::<AppState>();
    *crate::lock(&state.work_geometry) = Some(geometry);

    let now = Instant::now();
    let mut last = crate::lock(&state.work_geometry_saved_at);
    if let Some(previous) = *last
        && now.duration_since(previous) < SAVE_GAP
    {
        return;
    }
    *last = Some(now);
    save_geometry(&geometry);
}

/// The window went away (closed, locked, or the app is exiting): forget the
/// note it held, persist the last rectangle, and give the panel its topmost
/// state back.
pub fn on_destroyed(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    *crate::lock(&state.work_note) = None;
    if let Some(geometry) = *crate::lock(&state.work_geometry) {
        save_geometry(&geometry);
    }
    *crate::lock(&state.work_geometry_saved_at) = None;
    if let Some(panel) = app.get_webview_window("main") {
        let always_on_top = crate::lock(&state.settings).always_on_top;
        let _ = panel.set_always_on_top(always_on_top);
        let _ = panel.emit("work-window-closed", ());
    }
}

// Async on purpose: on Windows `build()` waits for the webview to be created,
// which needs the main thread to keep pumping events. A sync command runs on the
// main thread and the first open would hang the whole app.
#[tauri::command]
pub async fn open_work_window(window: WebviewWindow, rel_path: String) -> Result<(), String> {
    open(&window, &rel_path)
}

/// Open a note in the work window, from the lookup window.
///
/// The lookup window shows metadata only, and "open" means "show me this note
/// in a real editing surface". The lookup window then loses the focus and
/// hides itself, which is the right thing to do — the user moved on to the
/// note.
///
/// The **panel** is the window whose geometry and always-on-top state are
/// adjusted, so the main window is looked up rather than the caller.
#[tauri::command]
pub async fn open_note_from_lookup(app: tauri::AppHandle, rel_path: String) -> Result<(), String> {
    let Some(panel) = app.get_webview_window("main") else {
        return Err("侧板没有打开 / the panel is not open".into());
    };
    open(&panel, &rel_path)
}

/// The note the work window should show. Read on mount, because the event that
/// announced it may have been emitted before the window's listener existed.
#[tauri::command]
pub fn work_window_note(window: WebviewWindow) -> Option<String> {
    let state = window.state::<AppState>();
    crate::lock(&state.work_note).clone()
}

#[tauri::command]
pub fn close_work_window(app: AppHandle) {
    close(&app);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(x: i32, w: u32, h: u32) -> Rect {
        Rect { x, y: 0, w, h }
    }

    #[test]
    fn defaults_to_sixty_five_percent_centered() {
        let r = work_rect(work(0, 1920, 1040), None, 1.0);
        assert_eq!((r.w, r.h), (1248, 676));
        assert_eq!(r.x, (1920 - 1248) / 2);
        assert_eq!(r.y, (1040 - 676) / 2);
    }

    #[test]
    fn follows_the_monitor_the_panel_is_on() {
        // A second screen to the right: the window must not land on the primary.
        let r = work_rect(work(1920, 2560, 1400), None, 1.0);
        assert_eq!(r.w, 1664);
        assert!(r.x >= 1920);
        assert!(r.x + r.w as i32 <= 1920 + 2560);
    }

    #[test]
    fn a_saved_rectangle_is_honoured_inside_the_work_area() {
        let saved = Geometry {
            width: 720,
            height: 600,
            left: 40,
            top: 60,
        };
        let r = work_rect(work(0, 1920, 1040), Some(saved), 1.0);
        assert_eq!((r.x, r.y, r.w, r.h), (40, 60, 720, 600));
    }

    #[test]
    fn a_rectangle_from_a_bigger_monitor_is_pulled_back_on_screen() {
        // Remembered on a 4K screen, reopened on a laptop panel.
        let saved = Geometry {
            width: 2200,
            height: 1400,
            left: 3000,
            top: 900,
        };
        let r = work_rect(work(0, 1920, 1040), Some(saved), 1.0);
        assert!(r.w <= 1920 && r.h <= 1040);
        assert_eq!(r.x + r.w as i32, 1920);
        assert_eq!(r.y + r.h as i32, 1040);
    }

    #[test]
    fn the_minimum_size_survives_a_tiny_saved_rectangle() {
        let saved = Geometry {
            width: 120,
            height: 90,
            left: 0,
            top: 0,
        };
        let r = work_rect(work(0, 1920, 1040), Some(saved), 1.0);
        assert_eq!((r.w, r.h), (MIN_WIDTH, MIN_HEIGHT));
    }

    #[test]
    fn fractional_dpi_scales_size_and_offset_once() {
        let r = work_rect(work(0, 2880, 1620), None, 1.5);
        assert_eq!((r.w, r.h), (1872, 1053));
        let saved = Geometry {
            width: 800,
            height: 600,
            left: 100,
            top: 50,
        };
        let r = work_rect(work(0, 2880, 1620), Some(saved), 1.5);
        assert_eq!((r.x, r.y, r.w, r.h), (150, 75, 1200, 900));
    }

    #[test]
    fn a_negative_work_area_origin_is_respected() {
        // macOS puts a monitor left of the primary at negative coordinates.
        let r = work_rect(
            Rect {
                x: -1920,
                y: -200,
                w: 1920,
                h: 1080,
            },
            None,
            1.0,
        );
        assert_eq!(r.x, -1920 + (1920 - 1248) / 2);
        assert_eq!(r.y, -200 + (1080 - 702) / 2);
    }
}
