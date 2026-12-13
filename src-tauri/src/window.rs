//! Edge-docked side panel: pure geometry helpers plus the Tauri-side window
//! helpers that position, expand and collapse the main window.

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, Window};

use crate::AppState;
use crate::settings::Edge;

/// Width of the collapsed handle, in logical pixels.
pub const HANDLE_WIDTH: u32 = 14;
/// Height of the collapsed handle, in logical pixels.
pub const HANDLE_HEIGHT: u32 = 160;
/// Width of the expanded panel, in logical pixels.
pub const PANEL_WIDTH: u32 = 360;

/// A window rectangle. The pure helpers work in one consistent unit; `apply`
/// feeds them logical pixels and converts the result back to physical ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// The collapsed handle: a narrow strip pinned to `edge`, vertically centered
/// inside the work area.
pub fn handle_rect(work: Rect, edge: Edge) -> Rect {
    let x = match edge {
        Edge::Right => work.x + work.w.saturating_sub(HANDLE_WIDTH) as i32,
        Edge::Left => work.x,
    };
    let y = work.y + (work.h.saturating_sub(HANDLE_HEIGHT) / 2) as i32;
    Rect {
        x,
        y,
        w: HANDLE_WIDTH,
        h: HANDLE_HEIGHT,
    }
}

/// The expanded panel: `width` wide and as tall as the work area, pinned to
/// `edge`.
pub fn panel_rect(work: Rect, edge: Edge, width: u32) -> Rect {
    let x = match edge {
        Edge::Right => work.x + work.w.saturating_sub(width) as i32,
        Edge::Left => work.x,
    };
    Rect {
        x,
        y: work.y,
        w: width,
        h: work.h,
    }
}

/// Position and size the main window for `expanded`, using the configured edge
/// and the primary monitor's work area (v1 does not follow the cursor).
pub fn apply(window: &WebviewWindow, expanded: bool) -> tauri::Result<()> {
    let edge = window.state::<AppState>().settings.lock().unwrap().edge;
    let Some(monitor) = window.primary_monitor()? else {
        return Ok(());
    };

    // Monitor geometry is physical; the pure helpers are written in logical
    // pixels so the handle stays 12px wide on high-DPI screens.
    let scale = monitor.scale_factor();
    let work = monitor.work_area();
    let logical_work = Rect {
        x: (work.position.x as f64 / scale).round() as i32,
        y: (work.position.y as f64 / scale).round() as i32,
        w: (work.size.width as f64 / scale).round() as u32,
        h: (work.size.height as f64 / scale).round() as u32,
    };
    let rect = if expanded {
        panel_rect(logical_work, edge, PANEL_WIDTH)
    } else {
        handle_rect(logical_work, edge)
    };

    let position = PhysicalPosition::new(
        (rect.x as f64 * scale).round() as i32,
        (rect.y as f64 * scale).round() as i32,
    );
    let size = PhysicalSize::new(
        (rect.w as f64 * scale).round().max(1.0) as u32,
        (rect.h as f64 * scale).round().max(1.0) as u32,
    );
    window.set_position(position)?;
    window.set_size(size)?;
    Ok(())
}

/// Apply `expanded`, remember it for later re-layouts, and tell the frontend.
pub fn set_expanded(window: &WebviewWindow, expanded: bool) -> tauri::Result<()> {
    let state = window.state::<AppState>();
    // Resize FIRST, commit the state only if that worked.
    //
    // The two must never disagree about which view to paint. Committing first
    // meant a failed resize left the backend believing the panel was expanded
    // (or collapsed) while the window kept its old geometry - and with the
    // event emitted anyway, the UI would then paint the collapsed handle inside
    // a panel-sized window: a wide strip of gradient with nothing usable in it.
    // If the resize fails the caller gets the error, nothing is stored, and the
    // UI keeps whichever view the window actually shows.
    apply(window, expanded)?;
    state.expanded.store(expanded, Ordering::SeqCst);
    // Auto-lock timing starts when the panel collapses; an expanded panel
    // suspends it.
    *state.collapsed_at.lock().unwrap() = if expanded {
        None
    } else {
        Some(std::time::Instant::now())
    };
    let _ = window.emit("panel-expanded-changed", expanded);
    Ok(())
}

/// Toggle the panel: tray, single-instance relaunch and window requests all
/// funnel through here.
pub fn toggle(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let expanded = !window.state::<AppState>().expanded.load(Ordering::SeqCst);
    if expanded {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        if let Err(err) = set_expanded(&window, true) {
            eprintln!("切换侧板失败：{err}");
        }
    } else {
        // Ask the frontend to collapse so any pending editor autosave flushes
        // before the window shrinks.
        let _ = window.emit("collapse-requested", ());
    }
}

/// On focus loss the backend asks the frontend to collapse. The frontend
/// flushes any pending edit first and then calls `set_panel_expanded(false)`,
/// so nothing typed is lost.
pub fn on_focus_lost(window: &Window) {
    let state = window.state::<AppState>();
    if !state.expanded.load(Ordering::SeqCst) {
        return;
    }
    if state.settings.lock().unwrap().collapse_on_blur {
        let _ = window.emit("collapse-requested", ());
    }
}

/// Re-apply the geometry after a DPI change.
pub fn reapply(window: &Window) {
    let Some(webview) = window.app_handle().get_webview_window(window.label()) else {
        return;
    };
    let expanded = window.state::<AppState>().expanded.load(Ordering::SeqCst);
    if let Err(err) = apply(&webview, expanded) {
        eprintln!("重新定位侧板失败：{err}");
    }
}

#[tauri::command]
pub fn set_panel_expanded(window: WebviewWindow, expanded: bool) -> Result<(), String> {
    set_expanded(&window, expanded).map_err(|err| err.to_string())
}

/// The authoritative expanded state.
///
/// The frontend mirrors `panel-expanded-changed` events, but an event that
/// arrives before its listener is attached (a page reload, a slow start) is
/// lost forever and leaves the window expanded while the UI still paints the
/// collapsed handle. Reading the state on mount makes the two converge.
#[tauri::command]
pub fn panel_expanded(window: WebviewWindow) -> bool {
    window.state::<AppState>().expanded.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_pins_to_edges_without_overflow() {
        let work = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        let r = handle_rect(work, Edge::Right);
        assert_eq!((r.x, r.w), (1906, 14));
        assert_eq!(r.y, 440); // (1040-160)/2
        let l = handle_rect(work, Edge::Left);
        assert_eq!(l.x, 0);
    }

    #[test]
    fn panel_uses_full_work_height() {
        let work = Rect {
            x: 1920,
            y: 0,
            w: 2560,
            h: 1400,
        };
        let p = panel_rect(work, Edge::Right, 360);
        assert_eq!((p.x, p.w, p.y, p.h), (1920 + 2560 - 360, 360, 0, 1400));
    }
}
