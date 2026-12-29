use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    Right,
    Left,
}

/// The three model roles introduced in v0.4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiRoleKind {
    Chat,
    Embedding,
    Fast,
}

impl AiRoleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AiRoleKind::Chat => "chat",
            AiRoleKind::Embedding => "embedding",
            AiRoleKind::Fast => "fast",
        }
    }
}

/// Optional per-role connection settings. `use_chat` inherits the chat
/// provider/base URL (and therefore the chat key) unless turned off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiRoleSettings {
    pub use_chat: bool,
    pub provider: String,
    pub base_url: String,
    pub model: String,
}

impl Default for AiRoleSettings {
    fn default() -> Self {
        Self {
            use_chat: true,
            provider: String::new(),
            base_url: String::new(),
            model: String::new(),
        }
    }
}

/// Effective connection for one role after applying the inheritance rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiRoleConfig {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub key_role: &'static str,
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
    /// Semantic-search role; inherits the chat connection by default.
    pub embedding: AiRoleSettings,
    /// Cheap classification/translation role; falls back to the chat model.
    pub fast: AiRoleSettings,
    /// Provider/base-URL fingerprint whose outbound notice the user accepted.
    pub notice_acks: Vec<String>,
    /// Re-embed a note whenever its body changes.
    pub semantic_auto_update: bool,
    /// Encrypt a note as soon as the classifier calls it a secret. Off by
    /// default: encryption uses the vault key, so a wrong guess is not
    /// reversible without the master password.
    pub auto_encrypt_secret: bool,
}

impl AiSettings {
    /// Resolve the effective connection for `kind`, or `None` when the role is
    /// not fully configured. Connection fields are returned verbatim; the key
    /// lookup normalizes URLs when matching.
    pub fn role(&self, kind: AiRoleKind) -> Option<AiRoleConfig> {
        match kind {
            AiRoleKind::Chat => {
                if self.provider.trim().is_empty()
                    || self.base_url.trim().is_empty()
                    || self.model.trim().is_empty()
                {
                    return None;
                }
                Some(AiRoleConfig {
                    provider: self.provider.clone(),
                    base_url: self.base_url.clone(),
                    model: self.model.clone(),
                    key_role: "chat",
                })
            }
            AiRoleKind::Embedding => {
                let (provider, base_url) = if self.embedding.use_chat {
                    (&self.provider, &self.base_url)
                } else {
                    (&self.embedding.provider, &self.embedding.base_url)
                };
                if provider.trim().is_empty()
                    || base_url.trim().is_empty()
                    || self.embedding.model.trim().is_empty()
                {
                    return None;
                }
                Some(AiRoleConfig {
                    provider: provider.clone(),
                    base_url: base_url.clone(),
                    model: self.embedding.model.clone(),
                    key_role: if self.embedding.use_chat {
                        "chat"
                    } else {
                        "embedding"
                    },
                })
            }
            AiRoleKind::Fast => {
                let (provider, base_url) = if self.fast.use_chat {
                    (&self.provider, &self.base_url)
                } else {
                    (&self.fast.provider, &self.fast.base_url)
                };
                let model = if self.fast.model.trim().is_empty() {
                    &self.model
                } else {
                    &self.fast.model
                };
                if provider.trim().is_empty()
                    || base_url.trim().is_empty()
                    || model.trim().is_empty()
                {
                    return None;
                }
                Some(AiRoleConfig {
                    provider: provider.clone(),
                    base_url: base_url.clone(),
                    model: model.clone(),
                    key_role: if self.fast.use_chat { "chat" } else { "fast" },
                })
            }
        }
    }

    /// Whether the outbound notice for this provider/address was accepted,
    /// through either the v0.4 list or the legacy single ack.
    pub fn notice_accepted(&self, provider: &str, base_url: &str) -> bool {
        let fingerprint = notice_fingerprint(provider, base_url);
        self.notice_acks.iter().any(|ack| ack == &fingerprint)
            || self.notice_ack_for.as_deref() == Some(fingerprint.as_str())
    }
}

/// `provider|normalized-base-url`, the unit of the outbound notice ack.
pub fn notice_fingerprint(provider: &str, base_url: &str) -> String {
    format!(
        "{}|{}",
        provider,
        crate::ai::config::normalize_base_url(base_url)
    )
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
            embedding: AiRoleSettings::default(),
            fast: AiRoleSettings::default(),
            notice_acks: Vec::new(),
            semantic_auto_update: false,
            auto_encrypt_secret: false,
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
    /// The second global hotkey: clip the current clipboard straight into a
    /// note, without going through the panel.
    pub clip_hotkey: String,
    /// The third global hotkey: pop up the quick-lookup window.
    pub lookup_hotkey: String,
    pub capture_source: bool,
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
    /// Permanently delete trashed notes after this many days. 0 disables the
    /// sweep: the trash is the user's safety net, so nothing is removed unless
    /// they asked for a retention period.
    #[serde(default)]
    pub trash_purge_days: u32,
    /// Template for newly created note file names. `{id}` is the default and
    /// preserves `<ULID>.md`; `{date}`, `{time}` and `{slug}` are also accepted.
    #[serde(default = "default_note_filename_template")]
    pub note_filename_template: String,
    /// Clear the clipboard 30s after copying sensitive content.
    pub clipboard_clear: bool,
    /// Serve the phone capture page on the local network. Off by default: it
    /// opens a listening socket, so it is a deliberate, explained choice.
    #[serde(default)]
    pub lan_capture: bool,
    #[serde(default)]
    pub ai: AiSettings,
}

fn default_note_filename_template() -> String {
    "{id}".into()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            data_dir: None,
            edge: Edge::Right,
            collapse_on_blur: true,
            hotkey: "Ctrl+Alt+N".into(),
            clip_hotkey: "Ctrl+Alt+C".into(),
            lookup_hotkey: "Ctrl+Alt+K".into(),
            capture_source: true,
            autostart: false,
            always_on_top: true,
            theme: "system".into(),
            palette: "ink".into(),
            // Empty means "not chosen yet": the frontend follows the system
            // language on first load instead of always starting in Chinese.
            locale: String::new(),
            auto_lock_minutes: 5,
            trash_purge_days: 0,
            note_filename_template: default_note_filename_template(),
            clipboard_clear: true,
            lan_capture: false,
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

/// Settings could not be read for a transient reason.
#[derive(Debug)]
pub struct LoadError(pub std::io::Error);

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "读取设置失败：{}", self.0)
    }
}

/// How many times a transient read failure is retried before giving up.
const READ_ATTEMPTS: u32 = 3;
/// Gap between retries; an antivirus scan or a sync pull usually clears fast.
const READ_RETRY_GAP: std::time::Duration = std::time::Duration::from_millis(40);

/// Reads settings, telling "no file yet" and "corrupt file" apart from "could
/// not read it right now".
pub fn try_load(path: &Path) -> Result<AppSettings, LoadError> {
    match read_optional(path) {
        Ok(None) => Ok(AppSettings::default()),
        Ok(Some(text)) => match serde_json::from_str(&text) {
            Ok(mut settings) => {
                normalize_locale(&mut settings);
                Ok(settings)
            }
            Err(_) => {
                // A corrupt file must never silently point the app at the
                // default folder: that makes an intact library look empty and
                // the next save overwrites the old configuration. Keep a
                // timestamped backup, try to recover `dataDir` even from a
                // truncated file, and if that is impossible refuse to run with
                // defaults (the caller then refuses to save over the file).
                let recovered_data_dir = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("dataDir")
                            .or_else(|| value.get("data_dir"))
                            .and_then(|value| value.as_str())
                            .map(str::to_owned)
                    })
                    .or_else(|| recover_data_dir(&text));
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|delta| delta.as_millis())
                    .unwrap_or(0);
                let mut backup = path.as_os_str().to_owned();
                backup.push(format!(".bak-{stamp}"));
                let backup = PathBuf::from(backup);
                let _ = std::fs::copy(path, &backup);
                match recovered_data_dir {
                    Some(data_dir) => {
                        let repaired = AppSettings {
                            data_dir: Some(data_dir),
                            // Let the first load follow the system language again.
                            locale: String::new(),
                            ..Default::default()
                        };
                        // Write the repaired settings immediately so the next
                        // launch does not start over from a default data dir.
                        save(path, &repaired).map_err(LoadError)?;
                        Ok(repaired)
                    }
                    None => Err(LoadError(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "设置文件损坏且无法恢复数据目录；已另存备份，请修复或恢复设置文件后重启 / settings.json is corrupt and its data directory could not be recovered; a backup was kept and saving is disabled",
                    ))),
                }
            }
        },
        Err(err) => Err(err),
    }
}

/// Recover the `dataDir` string value from a (possibly truncated) JSON text.
/// Used only on the corrupt-file path; handles the common JSON string escapes
/// (including `\uXXXX`) so Windows backslashes survive.
fn recover_data_dir(text: &str) -> Option<String> {
    for key in ["\"dataDir\"", "\"data_dir\""] {
        let mut from = 0usize;
        while let Some(offset) = text[from..].find(key) {
            let after_key = from + offset + key.len();
            if let Some(after_colon) = text[after_key..].trim_start().strip_prefix(':') {
                let after_colon = after_colon.trim_start();
                let mut chars = after_colon.chars();
                if chars.next() == Some('"') {
                    let mut iter = chars.peekable();
                    let mut out = String::new();
                    let mut escaped = false;
                    while let Some(ch) = iter.next() {
                        if escaped {
                            match ch {
                                'n' => out.push('\n'),
                                'r' => out.push('\r'),
                                't' => out.push('\t'),
                                '"' => out.push('"'),
                                '\\' => out.push('\\'),
                                '/' => out.push('/'),
                                'u' => {
                                    let hex: String = iter.by_ref().take(4).collect();
                                    if let Some(decoded) =
                                        u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                                    {
                                        out.push(decoded);
                                    }
                                }
                                other => out.push(other),
                            }
                            escaped = false;
                        } else if ch == '\\' {
                            escaped = true;
                        } else if ch == '"' {
                            let trimmed = out.trim().to_owned();
                            if !trimmed.is_empty() {
                                return Some(trimmed);
                            }
                            break;
                        } else {
                            out.push(ch);
                        }
                    }
                }
            }
            from = after_key;
        }
    }
    None
}

/// Keep only the locales the UI actually ships. Anything else (a hand-edited
/// or future value) falls back to "not chosen yet", so the next load detects
/// the system language instead of rendering every label blank.
fn normalize_locale(settings: &mut AppSettings) {
    if settings.locale != "zh" && settings.locale != "en" {
        settings.locale.clear();
    }
}

pub fn save(path: &Path, s: &AppSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let data = serde_json::to_string_pretty(s).map_err(std::io::Error::other)?;
    crate::fsutil::atomic_write(path, data.as_bytes())
}

/// Reads the file, retrying a transient failure a few times.
///
/// `Ok(None)` means the file genuinely does not exist yet (first run); any other
/// failure is returned rather than hidden behind defaults.
fn read_optional(path: &Path) -> Result<Option<String>, LoadError> {
    let mut last: Option<std::io::Error> = None;
    for attempt in 0..READ_ATTEMPTS {
        match std::fs::read_to_string(path) {
            Ok(text) => return Ok(Some(text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                last = Some(err);
                if attempt + 1 < READ_ATTEMPTS {
                    std::thread::sleep(READ_RETRY_GAP);
                }
            }
        }
    }
    Err(LoadError(last.unwrap_or_else(|| {
        std::io::Error::other("unknown settings read failure")
    })))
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
        assert!(s.ai.embedding.use_chat);
        assert!(s.ai.fast.use_chat);
        assert!(s.ai.notice_acks.is_empty());
        assert!(!s.ai.semantic_auto_update);
    }

    #[test]
    fn old_settings_json_loads_role_defaults() {
        // A settings.json written before v0.4 has none of the new fields.
        let legacy = serde_json::json!({
            "ai": {
                "enabled": true,
                "provider": "openai",
                "baseUrl": "https://api.openai.com/v1",
                "model": "gpt-4o-mini",
                "allowEncrypted": true,
                "noticeAckFor": "openai|https://api.openai.com/v1",
            }
        });
        let parsed: AppSettings = serde_json::from_value(legacy).unwrap();
        assert!(parsed.ai.embedding.use_chat);
        assert_eq!(parsed.ai.embedding.model, "");
        assert!(parsed.ai.fast.use_chat);
        assert!(parsed.ai.notice_acks.is_empty());
        assert!(!parsed.ai.semantic_auto_update);
    }

    #[test]
    fn embedding_role_inherits_chat_connection_but_keeps_its_model() {
        let mut ai = AiSettings {
            provider: "siliconflow".into(),
            base_url: "https://api.siliconflow.cn/v1/".into(),
            model: "deepseek-chat".into(),
            ..Default::default()
        };
        ai.embedding.model = "BAAI/bge-m3".into();
        let role = ai.role(AiRoleKind::Embedding).unwrap();
        assert_eq!(role.provider, "siliconflow");
        assert_eq!(role.base_url, "https://api.siliconflow.cn/v1/");
        assert_eq!(role.model, "BAAI/bge-m3");
        assert_eq!(role.key_role, "chat");
    }

    #[test]
    fn fast_role_falls_back_to_the_chat_model() {
        let mut ai = AiSettings {
            model: "chat-m".into(),
            ..Default::default()
        };
        assert_eq!(ai.role(AiRoleKind::Fast).unwrap().model, "chat-m");
        ai.fast.model = "fast-m".into();
        let role = ai.role(AiRoleKind::Fast).unwrap();
        assert_eq!(role.model, "fast-m");
        assert_eq!(role.key_role, "chat");
    }

    #[test]
    fn independent_roles_require_their_own_key_role() {
        let mut ai = AiSettings::default();
        ai.embedding.use_chat = false;
        ai.embedding.provider = "openai".into();
        ai.embedding.base_url = "https://api.openai.com/v1".into();
        ai.embedding.model = "text-embedding-3-small".into();
        assert_eq!(
            ai.role(AiRoleKind::Embedding).unwrap().key_role,
            "embedding"
        );
    }

    #[test]
    fn embedding_role_is_unavailable_without_a_model() {
        let ai = AiSettings::default();
        assert!(ai.role(AiRoleKind::Embedding).is_none());
    }

    #[test]
    fn notice_ack_covers_every_role_on_the_same_provider() {
        let mut ai = AiSettings {
            notice_acks: vec![notice_fingerprint(
                "siliconflow",
                "https://api.siliconflow.cn/v1/",
            )],
            ..Default::default()
        };
        assert!(ai.notice_accepted("siliconflow", "https://api.siliconflow.cn/v1"));
        ai.notice_acks.clear();
        ai.notice_ack_for = Some(notice_fingerprint(
            "siliconflow",
            "https://api.siliconflow.cn/v1",
        ));
        assert!(ai.notice_accepted("siliconflow", "https://api.siliconflow.cn/v1/"));
        assert!(!ai.notice_accepted("openai", "https://api.openai.com/v1"));
    }

    #[test]
    fn defaults_when_file_missing() {
        let dir = tempfile::tempdir().unwrap();
        let s = try_load(&dir.path().join("settings.json")).unwrap();
        assert_eq!(s.hotkey, "Ctrl+Alt+N");
        assert_eq!(s.edge, Edge::Right);
        assert!(s.capture_source);
        assert_eq!(s.auto_lock_minutes, 5);
        assert!(s.clipboard_clear);
        assert!(
            s.locale.is_empty(),
            "first run must follow the system language"
        );
    }

    #[test]
    fn corrupt_file_without_recoverable_data_dir_is_not_replaced_by_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, b"not json").unwrap();
        assert!(
            try_load(&p).is_err(),
            "must refuse to run with an unknown data dir"
        );
        assert_eq!(std::fs::read(&p).unwrap(), b"not json", "original is kept");
        let backups: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("settings.json.bak-"))
            .collect();
        assert_eq!(
            backups.len(),
            1,
            "a timestamped backup copy exists: {backups:?}"
        );
    }

    #[test]
    fn a_corrupt_file_still_keeps_the_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        // Structurally valid JSON, but `autoLockMinutes` has the wrong type:
        // AppSettings fails, the data directory is still recoverable.
        std::fs::write(
            &p,
            br#"{"dataDir":"D:/notes","autoLockMinutes":"not a number"}"#,
        )
        .unwrap();
        let s = try_load(&p).unwrap();
        assert_eq!(s.data_dir.as_deref(), Some("D:/notes"));
        assert!(s.locale.is_empty(), "fall back to system detection");
    }

    /// A truncated file (the classic cloud-sync/antivirus failure) still keeps
    /// the data directory: losing it would open the wrong folder.
    #[test]
    fn a_truncated_file_still_recovers_the_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        std::fs::write(&p, br#"{"dataDir":"D:\\notes","hotkey":"Ctrl+Al"#).unwrap();
        let s = try_load(&p).unwrap();
        assert_eq!(s.data_dir.as_deref(), Some(r"D:\notes"));
        // The repaired file is written immediately for the next launch.
        let reloaded = try_load(&p).unwrap();
        assert_eq!(reloaded.data_dir.as_deref(), Some(r"D:\notes"));
    }

    #[test]
    fn an_unknown_locale_is_cleared_instead_of_blanking_the_ui() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        let s = AppSettings {
            locale: "fr".into(),
            ..Default::default()
        };
        save(&p, &s).unwrap();
        assert!(try_load(&p).unwrap().locale.is_empty());
    }

    /// A file we cannot read *right now* must not be reported as "defaults",
    /// because the caller would then save those defaults over the real file.
    #[test]
    fn an_unreadable_file_is_an_error_not_a_silent_default() {
        let dir = tempfile::tempdir().unwrap();
        // A directory in the file's place makes every read fail with a kind
        // other than `NotFound` — the same shape antivirus locking produces.
        let p = dir.path().join("settings.json");
        std::fs::create_dir(&p).unwrap();

        let error = try_load(&p).expect_err("应当返回错误而不是默认值");
        assert!(!error.to_string().is_empty(), "错误应当能展示给用户");
    }

    /// The retry exists because these failures are usually short-lived.
    #[test]
    fn a_missing_file_is_still_just_first_run() {
        let dir = tempfile::tempdir().unwrap();
        let s = try_load(&dir.path().join("settings.json")).unwrap();
        assert_eq!(s.hotkey, "Ctrl+Alt+N");
    }

    #[test]
    fn roundtrip_and_ignores_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        let s = AppSettings {
            edge: Edge::Left,
            hotkey: "Ctrl+Shift+S".into(),
            ..Default::default()
        };
        save(&p, &s).unwrap();
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        v["futureKey"] = serde_json::json!(1);
        std::fs::write(&p, v.to_string()).unwrap();
        assert_eq!(try_load(&p).unwrap(), s);
    }
}
