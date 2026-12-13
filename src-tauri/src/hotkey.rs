//! Global hotkey validation and registration helpers.
//!
//! A shortcut is accepted when it is a `+`-separated combination containing
//! at least one modifier (`Ctrl`/`Alt`/`Shift`/`Super`) and at least one
//! non-modifier key.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use crate::AppState;

const MODIFIERS: [&str; 4] = ["ctrl", "alt", "shift", "super"];

/// Whether `s` is a usable shortcut: one or more modifiers plus a key.
pub fn validate_shortcut(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return false;
    }

    let mut has_modifier = false;
    let mut has_key = false;
    for part in s.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return false;
        }
        if MODIFIERS.contains(&part.to_ascii_lowercase().as_str()) {
            has_modifier = true;
        } else {
            has_key = true;
        }
    }

    has_modifier && has_key
}

/// Whether `shortcut` is the configured "clip the clipboard" combination.
///
/// The plugin hands the same handler every registered shortcut, and `Shortcut`
/// carries a registration id that is not part of the user's setting, so the
/// comparison is on modifiers and key only.
pub fn is_clip_combo(app: &AppHandle, shortcut: &Shortcut) -> bool {
    let Some(state) = app.try_state::<AppState>() else {
        return false;
    };
    let configured = state.settings.lock().unwrap().clip_hotkey.clone();
    let Ok(clip) = configured.parse::<Shortcut>() else {
        return false;
    };
    clip.mods == shortcut.mods && clip.key == shortcut.key
}

/// Register `shortcut` as a global hotkey, surfacing a readable error so the
/// settings screen can show it.
pub fn register(app: &AppHandle, shortcut: &str) -> Result<(), String> {
    app.global_shortcut()
        .register(shortcut)
        .map_err(|err| format!("注册全局热键「{shortcut}」失败：{err}"))
}

/// Unregister a previously registered hotkey. Failures are non-fatal: the
/// shortcut may already be gone (e.g. it never registered at startup).
pub fn unregister(app: &AppHandle, shortcut: &str) {
    let _ = app.global_shortcut().unregister(shortcut);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_shortcuts() {
        assert!(validate_shortcut("Ctrl+Alt+N"));
        assert!(validate_shortcut("Ctrl+Shift+S"));
        assert!(!validate_shortcut("N"));
        assert!(!validate_shortcut("Ctrl+"));
        assert!(!validate_shortcut(""));
    }
}
