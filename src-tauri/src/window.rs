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
///
/// `work` is the monitor's **physical** work area and the result is physical
/// too; `scale` converts the logical handle size into physical pixels once, so
/// a fractional DPI never rounds twice.
pub fn handle_rect(work: Rect, edge: Edge, scale: f64) -> Rect {
    let width = (HANDLE_WIDTH as f64 * scale).round().max(1.0) as u32;
    let height = (HANDLE_HEIGHT as f64 * scale).round().max(1.0) as u32;
    let x = match edge {
        Edge::Right => work.x + work.w.saturating_sub(width) as i32,
        Edge::Left => work.x,
    };
    let y = work.y + (work.h.saturating_sub(height) / 2) as i32;
    Rect {
        x,
        y,
        w: width,
        h: height,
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
    let edge = crate::lock(&window.state::<AppState>().settings).edge;
    let Some(monitor) = window.primary_monitor()? else {
        return Ok(());
    };

    // Monitor geometry is physical. The handle and the panel are sized in
    // logical pixels so they keep their intended size on high-DPI screens;
    // the conversion is a single multiplication per edge — never a
    // divide-then-multiply round trip, which rounded twice and left a 1px
    // gap (or a 1px overlap into the taskbar) at 125%/150%/175% scaling.
    let scale = monitor.scale_factor();
    let work = monitor.work_area();
    let work_rect = Rect {
        x: work.position.x,
        y: work.position.y,
        w: work.size.width,
        h: work.size.height,
    };
    let panel_w = (PANEL_WIDTH as f64 * scale).round().max(1.0) as u32;
    let rect = if expanded {
        panel_rect(work_rect, edge, panel_w)
    } else {
        handle_rect(work_rect, edge, scale)
    };

    let position = PhysicalPosition::new(rect.x, rect.y);
    let size = PhysicalSize::new(rect.w, rect.h);
    // Collapse first (narrow), then move: shrinking while the window still
    // spans the old width made it briefly overlap the neighbouring monitor,
    // which raised a DPI change that re-applied the expanded geometry.
    if expanded {
        window.set_position(position)?;
        window.set_size(size)?;
    } else {
        window.set_size(size)?;
        window.set_position(position)?;
    }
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
    // Expanding or collapsing is user activity; auto-lock counts inactivity in
    // either state rather than pausing while the panel is open.
    crate::touch_activity(&state);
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
    // Focus moved to our own work window, not to another app. Collapsing here
    // would hide the panel the user is coming back to — and the work window is
    // opened precisely so they can come back.
    if crate::work::is_open(window.app_handle()) {
        return;
    }
    if crate::lock(&state.settings).collapse_on_blur {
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
        let r = handle_rect(work, Edge::Right, 1.0);
        assert_eq!((r.x, r.w), (1906, 14));
        assert_eq!(r.y, 440); // (1040-160)/2
        let l = handle_rect(work, Edge::Left, 1.0);
        assert_eq!(l.x, 0);
    }

    #[test]
    fn fractional_dpi_never_leaves_a_gap_at_the_edge() {
        // 150% scaling: the handle is 21 physical pixels wide and must sit
        // flush against the right edge (no 1px gap, no overflow).
        let work = Rect {
            x: 0,
            y: 0,
            w: 2880,
            h: 1620,
        };
        let r = handle_rect(work, Edge::Right, 1.5);
        assert_eq!(r.w, 21);
        assert_eq!(r.x + r.w as i32, 2880);
        assert!(r.x + r.w as i32 <= work.x + work.w as i32);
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
