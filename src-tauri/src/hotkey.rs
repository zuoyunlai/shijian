//! Global hotkey validation and registration helpers.
//!
//! A shortcut is accepted when it is a `+`-separated combination containing
//! at least one modifier (`Ctrl`/`Alt`/`Shift`/`Super`) and at least one
//! non-modifier key.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use crate::AppState;

/// Modifier names the global-shortcut plugin understands.
///
/// `Cmd`/`Command`/`Meta` are folded into `Super`: on macOS that is what the
/// Command key is, and the plugin's own parser only accepts `Super`. Without
/// this, a macOS user typing the natural `Cmd+Shift+N` had their shortcut
/// rejected as "invalid" with no explanation.
const MODIFIERS: [&str; 7] = ["ctrl", "alt", "shift", "super", "cmd", "command", "meta"];

/// Normalizes a shortcut so the plugin's parser accepts it.
///
/// macOS-style modifier names are rewritten to the plugin's spelling; every
/// other character passes through untouched.
pub fn normalize_shortcut(s: &str) -> String {
    s.split('+')
        .map(|part| match part.trim().to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" => "Super".to_string(),
            _ => part.trim().to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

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
    matches_combo(app, "clip_hotkey", shortcut)
}

/// Whether `shortcut` is the configured "quick lookup" combination.
pub fn is_lookup_combo(app: &AppHandle, shortcut: &Shortcut) -> bool {
    matches_combo(app, "lookup_hotkey", shortcut)
}

/// Whether `shortcut` matches the combination stored under `field`.
fn matches_combo(app: &AppHandle, field: &str, shortcut: &Shortcut) -> bool {
    let Some(state) = app.try_state::<AppState>() else {
        return false;
    };
    let configured = match field {
        "clip_hotkey" => crate::lock(&state.settings).clip_hotkey.clone(),
        "lookup_hotkey" => crate::lock(&state.settings).lookup_hotkey.clone(),
        _ => String::new(),
    };
    let Ok(parsed) = normalize_shortcut(&configured).parse::<Shortcut>() else {
        return false;
    };
    parsed.mods == shortcut.mods && parsed.key == shortcut.key
}

/// Register `shortcut` as a global hotkey, surfacing a readable error so the
/// settings screen can show it.
pub fn register(app: &AppHandle, shortcut: &str) -> Result<(), String> {
    let normalized = normalize_shortcut(shortcut);
    let parsed: Shortcut = normalized
        .parse()
        .map_err(|err| format!("热键「{normalized}」无法识别：{err}"))?;
    app.global_shortcut()
        .register(parsed)
        .map_err(|err| format!("注册全局热键「{normalized}」失败：{err}"))
}

/// Unregister a previously registered hotkey. Failures are non-fatal: the
/// shortcut may already be gone (e.g. it never registered at startup).
pub fn unregister(app: &AppHandle, shortcut: &str) {
    let Ok(parsed) = normalize_shortcut(shortcut).parse::<Shortcut>() else {
        return;
    };
    let _ = app.global_shortcut().unregister(parsed);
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

    /// A macOS user types `Cmd+Shift+N`; the plugin's parser only knows
    /// `Super`, so the name has to be translated before registration.
    #[test]
    fn macos_modifier_names_are_translated() {
        assert!(validate_shortcut("Cmd+Shift+N"));
        assert_eq!(normalize_shortcut("Cmd+Shift+N"), "Super+Shift+N");
        assert_eq!(normalize_shortcut("command+alt+space"), "Super+alt+space");
        // Windows-style shortcuts are left alone.
        assert_eq!(normalize_shortcut("Ctrl+Alt+N"), "Ctrl+Alt+N");
    }
}
