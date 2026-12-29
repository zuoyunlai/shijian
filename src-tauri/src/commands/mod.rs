// Thin Tauri command wrappers: lock the app state, delegate to `Core`, and
// surface errors to the frontend as strings.
//
// Commands that remain synchronous only read or update in-memory state and
// return immediately (no disk/network I/O, safe on the main thread). Anything
// that touches disk, derives a key or walks the library is `async` and goes
// through `run_blocking` so it never freezes the panel, tray or hotkey.

use std::path::PathBuf;

use tauri::{Emitter, Manager, State};

use crate::AppState;
use crate::core::{
    BatchResult, NotePage, NotePatch, NoteRecord, NoteSummary, NoteVersion, NoteVersionContent,
    ReviewDigest, SaveResult, ScanHealthDto, ScanResult, TrashEntryDto, VaultStatus,
};
use crate::index::DuplicateGroup;
use crate::settings::{self as app_settings, AppSettings};
use crate::vault::crypto::VaultError;

/// Minimum master password length (also enforced by the settings UI).
const MIN_PASSWORD_LEN: usize = 8;

/// How long sensitive clipboard content survives unchanged.
const CLIPBOARD_CLEAR_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// Note files read per chunk while a manual rebuild scans outside the global
/// core lock. Yielding between chunks lets the panel, watcher and autosave
/// acquire the lock during a large library scan.
const REBUILD_CHUNK_ROWS: usize = 200;

/// How many times a chunked rebuild restarts when a write landed mid-scan.
const REBUILD_ATTEMPTS: usize = 2;

fn to_message(err: anyhow::Error) -> String {
    // `err.to_string()` prints only the outermost anyhow context, which is
    // why a failed trash move surfaced as just `trash note notes/…md` with no
    // OS cause. The alternate form keeps the whole chain: context: cause.
    format!("{err:#}")
}

/// Prefix a delete failure with a stable, translatable phrase while keeping
/// the underlying cause in the message for diagnostics.
fn delete_error_message(err: anyhow::Error) -> String {
    format!("无法删除便签（移入回收站失败）：{err:#}")
}

fn vault_message(err: VaultError) -> String {
    err.to_string()
}

mod agent;
mod audit;
mod clipboard;
mod history;
mod lan;
mod lookup;
mod maintenance;
mod notes;
mod review;
mod search;
mod settings;
mod system;
mod trash;
mod vault;

pub use agent::*;
pub use audit::*;
pub use clipboard::*;
pub use history::*;
pub use lan::*;
pub use lookup::*;
pub use maintenance::*;
pub use notes::*;
pub use review::*;
pub use search::*;
pub use settings::*;
pub use system::*;
pub use trash::*;
pub use vault::*;

fn captured_source(state: &AppState) -> Option<crate::core::CapturedSource> {
    if !crate::lock(&state.settings).capture_source {
        return None;
    }
    crate::capture::recent_context(std::time::Duration::from_secs(300)).map(|context| {
        crate::core::CapturedSource {
            title: context.title,
            app: context.app,
        }
    })
}

/// Writes sensitive text to the clipboard.
///
/// On Windows the text and three privacy flags (`CanIncludeInClipboardHistory`,
/// `CanUploadToCloudClipboard`, `ExcludeClipboardContentFromMonitorProcessing`)
/// go into the same clipboard transaction, so `Win+V`, the cloud clipboard and
/// clipboard monitors never see the secret. Elsewhere the ordinary write is
/// used.
fn write_clipboard(app: &tauri::AppHandle, text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        // Windows writes through the clipboard API directly (to carry the
        // privacy flags), so the handle is unused *on this platform only*.
        let _ = app;
        crate::clipboard::write_sensitive(text)
    }
    #[cfg(not(windows))]
    {
        use tauri_plugin_clipboard_manager::ClipboardExt;
        app.clipboard()
            .write_text(text.to_owned())
            .map_err(|err| format!("写入剪贴板失败：{err}"))
    }
}

/// 弹一条系统通知并记住它指向哪条便签；点击时发 `event` 让前端打开便签。
fn show_note_toast(
    app: &tauri::AppHandle,
    rel_path: String,
    title: String,
    body: String,
    event: &'static str,
) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;

    let state = app.state::<AppState>();
    let id = state
        .toast_seq
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    {
        let mut toasts = crate::lock(&state.toast_targets);
        toasts.push((id, rel_path, event));
        // Toasts nobody clicks would otherwise accumulate for the whole run.
        if toasts.len() > 32 {
            toasts.remove(0);
        }
    }
    // `notify-rust` cannot update a shown toast, so an id only has to be unique
    // within this run, which the counter above guarantees.
    if let Err(err) = app
        .notification()
        .builder()
        .id(id)
        .title(title)
        .body(body)
        .show()
    {
        crate::lock(&state.toast_targets).retain(|(other, _, _)| *other != id);
        return Err(err.to_string());
    }
    Ok(())
}

/// Merge a full settings payload into the authoritative state.
///
/// `data_dir` and the outbound notice acks are owned by dedicated commands
/// (`init_data_dir` and `ai_accept_notice`): the settings form must not be able
/// to rewrite either, even accidentally.
fn merge_settings_payload(old: &AppSettings, incoming: AppSettings) -> AppSettings {
    let mut merged = incoming;
    merged.data_dir = old.data_dir.clone();
    merged.ai.notice_acks = old.ai.notice_acks.clone();
    merged.ai.notice_ack_for = old.ai.notice_ack_for.clone();
    merged
}

/// Whether `target` is `base` itself or lives inside it.
fn same_or_inside(base: &std::path::Path, target: &std::path::Path) -> bool {
    let normalize =
        |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let base = normalize(base);
    let target = normalize(target);
    target == base || target.starts_with(&base)
}

/// Message shown when a worker thread panics or is cancelled.
pub(crate) const WORKER_FAILED: &str =
    "后台任务失败，请重试 / Background task failed, please retry";

/// Sensitive commands are only valid from the main panel. The `work` window
/// renders note content (the larger attack surface) and has no legitimate
/// reason to unlock the vault, read the clipboard, change settings or switch
/// the data directory; rejecting by the caller's webview label is a cheap
/// defense-in-depth layer until per-window command ACLs are configured.
pub(crate) fn require_main(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("该操作只能在主面板执行 / This action is only available from the main window".into())
    }
}

/// Sensitive commands are valid from the main panel **and** the lookup window.
///
/// The lookup window shows note metadata only and exists to copy a note or
/// open it, so it needs the clipboard. It does not need the rest: the work
/// window stays excluded because it renders note content.
pub(crate) fn require_main_or_lookup(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() == "main" || window.label() == crate::lookup::LABEL {
        Ok(())
    } else {
        Err("该操作只能在主面板或查找窗执行 / This action is only available from the main panel or the lookup window".into())
    }
}

/// How a command's return type reacts when its worker thread fails.
///
/// Commands that already return `Result` surface the error; commands whose
/// type has a sensible empty value fall back to it. Either way a panicking
/// body fails only that one call instead of poisoning future joins with a
/// re-`panic!` (the old behaviour crashed the release build on the next call
/// with a non-`Clone` `JoinError`, and on unwind builds wedged the caller).
pub(crate) trait FromJoinError {
    fn from_join_error(message: String) -> Self;
}

impl<T> FromJoinError for Result<T, String> {
    fn from_join_error(message: String) -> Self {
        Err(message)
    }
}

impl<T> FromJoinError for Vec<T> {
    fn from_join_error(_message: String) -> Self {
        Vec::new()
    }
}

impl<T> FromJoinError for Option<T> {
    fn from_join_error(_message: String) -> Self {
        None
    }
}

impl FromJoinError for () {
    fn from_join_error(_message: String) {}
}

impl FromJoinError for NotePage {
    fn from_join_error(_message: String) -> Self {
        NotePage {
            items: Vec::new(),
            total: 0,
        }
    }
}

impl FromJoinError for ReviewDigest {
    fn from_join_error(_message: String) -> Self {
        ReviewDigest {
            day: String::new(),
            captured: Vec::new(),
            todos: Vec::new(),
            older: Vec::new(),
            weekly: None,
        }
    }
}

impl FromJoinError for ScanHealthDto {
    fn from_join_error(message: String) -> Self {
        ScanHealthDto {
            total: 0,
            readable: 0,
            skipped: Vec::new(),
            scan_error: Some(message),
            index_error: None,
            undecryptable: 0,
        }
    }
}

impl FromJoinError for crate::core::InboxImportReport {
    fn from_join_error(_message: String) -> Self {
        Self::default()
    }
}

/// Maps a `JoinHandle` result to the command's return type without panicking.
fn join_outcome<R: FromJoinError>(outcome: Result<R, impl std::fmt::Display>) -> R {
    match outcome {
        Ok(value) => value,
        Err(err) => {
            eprintln!("后台任务失败：{err}");
            R::from_join_error(WORKER_FAILED.to_owned())
        }
    }
}

/// Runs a blocking command body on a worker thread.
///
/// Tauri runs a synchronous command on the main thread, so a command that
/// derives a key, walks the whole library or copies a database would freeze
/// the panel, the tray and the global hotkey while it works. The body still
/// takes the same locks; it simply does not run on the UI thread.
///
/// A panicking or cancelled worker is reported as a failed call (an `Err` for
/// `Result` commands, an empty fallback for the rest) instead of re-panicking.
pub(crate) async fn run_blocking<F, R>(app: tauri::AppHandle, body: F) -> R
where
    F: FnOnce(&AppState) -> R + Send + 'static,
    R: FromJoinError + Send + 'static,
{
    join_outcome(
        tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<AppState>();
            body(&state)
        })
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_data_dir_counts_markdown_notes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        std::fs::write(dir.path().join("notes/a.md"), "x").unwrap();
        std::fs::write(dir.path().join("notes/b.md"), "x").unwrap();
        std::fs::write(dir.path().join("notes/c.txt"), "x").unwrap();
        std::fs::write(dir.path().join("notes/broken.md"), b"\xff").unwrap();
        let result = tauri::async_runtime::block_on(scan_data_dir(
            dir.path().to_string_lossy().into_owned(),
        ));
        // Counts files, not parseable notes: the broken file still counts.
        assert_eq!(result.note_count, 3);
    }

    #[test]
    fn scan_data_dir_missing_directory_is_zero() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("not-there");
        let result =
            tauri::async_runtime::block_on(scan_data_dir(missing.to_string_lossy().into_owned()));
        assert_eq!(result.note_count, 0);
    }

    #[test]
    fn panicking_worker_returns_error_instead_of_repanicking() {
        // A panicking body must fail only this call: `Result` commands get
        // `Err(WORKER_FAILED)`, and value commands fall back to empty.
        let failed: Result<Vec<String>, String> = join_outcome(tauri::async_runtime::block_on(
            tauri::async_runtime::spawn_blocking(|| -> Result<Vec<String>, String> {
                panic!("injected worker panic");
            }),
        ));
        assert_eq!(failed, Err(WORKER_FAILED.to_owned()));

        let empty: Vec<String> = join_outcome(tauri::async_runtime::block_on(
            tauri::async_runtime::spawn_blocking(|| -> Vec<String> {
                panic!("injected worker panic");
            }),
        ));
        assert!(empty.is_empty());

        // The worker thread is gone, but the runtime and process are healthy.
        let ok = join_outcome(tauri::async_runtime::block_on(
            tauri::async_runtime::spawn_blocking(|| -> Result<u8, String> { Ok(7) }),
        ));
        assert_eq!(ok, Ok(7));
    }

    #[test]
    fn saving_settings_cannot_rewrite_notice_acks_or_data_dir() {
        let accepted =
            crate::settings::notice_fingerprint("deepseek", "https://api.deepseek.com/v1");
        let old = AppSettings {
            data_dir: Some("D:/old".into()),
            ai: app_settings::AiSettings {
                notice_acks: vec![accepted.clone()],
                notice_ack_for: Some(accepted.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        let incoming = AppSettings {
            data_dir: Some("D:/new".into()),
            ai: app_settings::AiSettings {
                notice_acks: vec!["forged|https://evil.example".into()],
                notice_ack_for: None,
                ..Default::default()
            },
            ..Default::default()
        };

        let merged = merge_settings_payload(&old, incoming);
        assert_eq!(merged.data_dir.as_deref(), Some("D:/old"));
        assert_eq!(merged.ai.notice_acks, vec![accepted.clone()]);
        assert_eq!(merged.ai.notice_ack_for, Some(accepted));
    }

    #[test]
    fn delete_errors_keep_the_underlying_cause_and_a_translatable_prefix() {
        let err = anyhow::anyhow!("sharing violation (os error 32)")
            .context("trash note notes/01MA4TNG3S071JH0PJKAPYXMYJ.md");
        let generic = to_message(err);
        assert!(generic.contains("trash note notes/01MA4TNG3S071JH0PJKAPYXMYJ.md"));
        assert!(generic.contains("sharing violation (os error 32)"));

        let err = anyhow::anyhow!("sharing violation (os error 32)")
            .context("trash note notes/01MA4TNG3S071JH0PJKAPYXMYJ.md");
        let delete = delete_error_message(err);
        assert!(delete.starts_with("无法删除便签（移入回收站失败）："));
        assert!(delete.contains("sharing violation (os error 32)"));
    }
}
