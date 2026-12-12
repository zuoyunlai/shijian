use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    Right,
    Left,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    pub enabled: bool,
    /// "deepseek" | "openai" | "custom".
    pub provider: String,
    pub base_url: String,
    pub model: String,
    /// Allow the assistant to read the plaintext of encrypted notes.
    pub allow_encrypted: bool,
    /// The "encrypted notes stay hidden" notice key the user already acknowledged.
    pub notice_ack_for: Option<String>,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "deepseek".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            allow_encrypted: false,
            notice_ack_for: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub data_dir: Option<String>,
    pub edge: Edge,
    pub collapse_on_blur: bool,
    pub hotkey: String,
    pub capture_source: bool,
    pub favicon: bool,
    pub autostart: bool,
    pub always_on_top: bool,
    /// "light" | "dark" | "system".
    pub theme: String,
    /// "ink" | "amber" | "forest" | "indigo" | "violet".
    pub palette: String,
    /// "zh" | "en".
    pub locale: String,
    /// Minutes the panel must stay collapsed before the vault auto-locks.
    pub auto_lock_minutes: u32,
    /// Clear the clipboard 30s after copying sensitive content.
    pub clipboard_clear: bool,
    #[serde(default)]
    pub ai: AiSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            data_dir: None,
            edge: Edge::Right,
            collapse_on_blur: true,
            hotkey: "Ctrl+Alt+N".into(),
            capture_source: true,
            favicon: true,
            autostart: false,
            always_on_top: true,
            theme: "system".into(),
            palette: "ink".into(),
            locale: "zh".into(),
            auto_lock_minutes: 5,
            clipboard_clear: true,
            ai: AiSettings::default(),
        }
    }
}

pub fn settings_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("suishouji")
        .join("settings.json")
}

pub fn load(path: &Path) -> AppSettings {
    let Ok(text) = std::fs::read_to_string(path) else {
        return AppSettings::default();
    };

    match serde_json::from_str(&text) {
        Ok(settings) => settings,
        Err(_) => {
            let mut backup = path.as_os_str().to_owned();
            backup.push(".bak");
            let _ = std::fs::rename(path, PathBuf::from(backup));
            AppSettings::default()
        }
    }
}

pub fn save(path: &Path, s: &AppSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let data = serde_json::to_string_pretty(s).map_err(std::io::Error::other)?;

    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);

    std::fs::write(&tmp, data)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_settings_defaults() {
        let s = AppSettings::default();
        assert!(!s.ai.enabled);
        assert_eq!(s.ai.provider, "deepseek");
        assert_eq!(s.ai.base_url, "https://api.deepseek.com/v1");
        assert_eq!(s.ai.model, "deepseek-chat");
        assert!(!s.ai.allow_encrypted);
        assert_eq!(s.ai.notice_ack_for, None);
    }

    #[test]
    fn defaults_when_file_missing() {
        let dir = tempfile::tempdir().unwrap();
        let s = load(&dir.path().join("settings.json"));
        assert_eq!(s.hotkey, "Ctrl+Alt+N");
        assert_eq!(s.edge, Edge::Right);
        assert!(s.capture_source);
        assert_eq!(s.auto_lock_minutes, 5);
        assert!(s.clipboard_clear);
    }

    #[test]
    fn corrupt_file_is_backed_up_and_defaults_returned() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, b"not json").unwrap();
        let s = load(&p);
        assert_eq!(s.hotkey, "Ctrl+Alt+N");
        assert!(dir.path().join("settings.json.bak").exists());
    }

    #[test]
    fn roundtrip_and_ignores_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        let mut s = AppSettings::default();
        s.edge = Edge::Left;
        s.hotkey = "Ctrl+Shift+S".into();
        save(&p, &s).unwrap();
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        v["futureKey"] = serde_json::json!(1);
        std::fs::write(&p, v.to_string()).unwrap();
        assert_eq!(load(&p), s);
    }
}
