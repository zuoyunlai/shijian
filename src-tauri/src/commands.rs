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
use crate::settings::{self, AppSettings};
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

/// Resets the auto-lock idle timer whenever the user interacts with the panel.
#[tauri::command]
pub fn touch_activity(state: State<'_, AppState>) {
    crate::touch_activity(&state);
}

#[tauri::command]
pub async fn list_notes(app: tauri::AppHandle) -> Vec<NoteRecord> {
    // Full bodies for the views that explicitly need all of them (todo scan).
    run_blocking(app, |state| crate::lock(&state.core).list()).await
}

#[tauri::command]
pub async fn list_note_page(app: tauri::AppHandle, offset: usize, limit: usize) -> NotePage {
    run_blocking(app, move |state| {
        crate::lock(&state.core).list_page(offset, limit)
    })
    .await
}

/// 全库标签频率词表，供采集理解复用已有标签写法；后端按库缓存。
#[tauri::command]
pub async fn note_tag_vocabulary(app: tauri::AppHandle) -> Vec<String> {
    run_blocking(app, |state| crate::lock(&state.core).tag_vocabulary()).await
}

#[tauri::command]
pub async fn get_note(app: tauri::AppHandle, rel_path: String) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core).get(&rel_path).map_err(to_message)
    })
    .await
}

/// Foreground source for a brand-new note, when capture is enabled.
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

#[tauri::command]
pub async fn create_note(
    app: tauri::AppHandle,
    body: Option<String>,
) -> Result<NoteRecord, String> {
    // Capture the source before the note exists so the foreground window that
    // was active a moment ago (the browser) still comes back as fresh.
    run_blocking(app, move |state| {
        let source = captured_source(state);
        crate::lock(&state.core)
            .create(body, source)
            .map_err(to_message)
    })
    .await
}

/// Creates a note whose body is encrypted before it first touches disk.
#[tauri::command]
pub async fn create_encrypted_note(
    app: tauri::AppHandle,
    body: Option<String>,
) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        let source = captured_source(state);
        crate::lock(&state.core)
            .create_encrypted(body, source)
            .map_err(to_message)
    })
    .await
}

/// Atomically duplicates one note (preserving encryption without ever writing
/// a plaintext copy to disk).
#[tauri::command]
pub async fn duplicate_note(app: tauri::AppHandle, rel_path: String) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .duplicate(&rel_path)
            .map_err(to_message)
    })
    .await
}
/// The `SourceURL:` of the current clipboard's `HTML Format` payload, if any.
/// Returns `None` when source capture is disabled.
#[tauri::command]
pub async fn clipboard_source(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Option<String> {
    if window.label() != "main" {
        return None;
    }
    // Reads the CF_HTML payload (up to 4 MiB) and scans it; keep that off the
    // main thread so a large copied page cannot freeze the panel.
    run_blocking(app, |state| {
        if !crate::lock(&state.settings).capture_source {
            return None;
        }
        crate::capture::read_clipboard_source()
    })
    .await
}

/// The plain text the user selected elsewhere, plus its source URL when known.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardExcerpt {
    pub text: String,
    pub url: Option<String>,
}

/// Reads the selected fragment out of the clipboard's HTML payload.
///
/// Strictly offline: the fragment is already in the payload the user copied,
/// so this never fetches the page. `None` means there was no usable fragment,
/// and the caller should fall back to the clipboard's plain text.
#[tauri::command]
pub async fn clipboard_excerpt(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Option<ClipboardExcerpt> {
    if window.label() != "main" {
        return None;
    }
    run_blocking(app, |state| {
        let (text, url) = crate::capture::read_clipboard_excerpt()?;
        // The URL is part of the "remember the source" feature, so it follows that
        // setting; the selected text itself is just what the user copied.
        let capture_source = crate::lock(&state.settings).capture_source;
        Some(ClipboardExcerpt {
            text,
            url: if capture_source { url } else { None },
        })
    })
    .await
}

#[tauri::command]
pub async fn save_note(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    rel_path: String,
    patch: NotePatch,
) -> Result<SaveResult, String> {
    let from_work = window.label() == "work";
    run_blocking(app, move |state| {
        if from_work {
            // The work window edits one note at a time; even if its webview
            // were compromised it must not be able to overwrite an arbitrary
            // note path through `save_note`.
            let current = crate::lock(&state.work_note).clone();
            if current.as_deref() != Some(rel_path.as_str()) {
                return Err(
                    "工作窗只能保存当前便签 / The work window can only save its current note"
                        .into(),
                );
            }
        }
        crate::lock(&state.core)
            .save(&rel_path, patch)
            .map_err(to_message)
    })
    .await
}

/// Moves a blank, source-free note to the trash so abandoned hotkey-created
/// notes do not accumulate. Returns `false` when the note still has content.
#[tauri::command]
pub async fn discard_empty_note(app: tauri::AppHandle, rel_path: String) -> Result<bool, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .discard_empty(&rel_path)
            .map_err(to_message)
    })
    .await
}

/// Moves every blank note to the trash; returns how many went.
///
/// Goes through the trash on purpose: a bulk sweep is exactly the place where a
/// wrong rule would be unrecoverable.
#[tauri::command]
pub async fn purge_empty_notes(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Result<usize, String> {
    require_main(&window)?;
    run_blocking(app, |state| {
        crate::lock(&state.core).purge_empty().map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn save_pasted_image(
    app: tauri::AppHandle,
    rel_path: String,
    data: Vec<u8>,
    ext: String,
) -> Result<String, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .save_image(&rel_path, data, &ext)
            .map_err(to_message)
    })
    .await
}

/// 附件的 base64 `data:` URL。加密便签的附件在内存中解密，不落盘。
#[tauri::command]
pub async fn attachment_data_url(
    app: tauri::AppHandle,
    rel_path: String,
    name: String,
) -> Result<String, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .attachment_data_url(&rel_path, &name)
            .map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn ack_duplicate(app: tauri::AppHandle, rel_path: String) {
    run_blocking(app, move |state| {
        crate::lock(&state.core).ack(&rel_path);
    })
    .await
}

#[tauri::command]
pub async fn delete_note(app: tauri::AppHandle, rel_path: String) -> Result<(), String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .delete(&rel_path)
            .map_err(delete_error_message)
    })
    .await
}

#[tauri::command]
pub async fn list_trash(app: tauri::AppHandle) -> Vec<TrashEntryDto> {
    run_blocking(app, |state| crate::lock(&state.core).list_trash()).await
}

#[tauri::command]
pub async fn restore_note(app: tauri::AppHandle, trash_name: String) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .restore(&trash_name)
            .map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn purge_trash_entry(app: tauri::AppHandle, trash_name: String) -> Result<(), String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .purge_entry(&trash_name)
            .map_err(to_message)
    })
    .await
}

/// Versions of one note, newest first.
#[tauri::command]
pub async fn note_history(
    app: tauri::AppHandle,
    rel_path: String,
) -> Result<Vec<NoteVersion>, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .note_history(&rel_path)
            .map_err(to_message)
    })
    .await
}

/// Text of one version, for read-only preview. An encrypted version reads as
/// locked (empty body) while the vault is locked.
#[tauri::command]
pub async fn note_history_read(
    app: tauri::AppHandle,
    rel_path: String,
    version: String,
) -> Result<NoteVersionContent, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .read_note_version(&rel_path, &version)
            .map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn note_history_delete(
    app: tauri::AppHandle,
    rel_path: String,
    version: String,
) -> Result<(), String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .delete_note_version(&rel_path, &version)
            .map_err(to_message)
    })
    .await
}

/// Deletes every version of one note; returns how many went.
#[tauri::command]
pub async fn note_history_clear(app: tauri::AppHandle, rel_path: String) -> Result<usize, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .clear_note_history(&rel_path)
            .map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn search_notes(app: tauri::AppHandle, query: String) -> Vec<NoteSummary> {
    run_blocking(app, move |state| {
        crate::lock(&state.core).search_summaries(&query)
    })
    .await
}

/// Resolves an Obsidian-style `[[target]]` link to the note path it names.
#[tauri::command]
pub async fn resolve_note_link(app: tauri::AppHandle, target: String) -> Option<String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core).resolve_wikilink(&target)
    })
    .await
}

/// 每日回顾：今天新增、未完成待办、沉睡便签，全部由本地规则聚合。
///
/// Returns lightweight rows (metadata plus one preview line), never full
/// bodies, and goes through the index instead of assuming the first page of
/// the list is the whole library.
#[tauri::command]
pub async fn review_digest(app: tauri::AppHandle) -> ReviewDigest {
    run_blocking(app, |state| crate::lock(&state.core).review_digest()).await
}

/// Records notes opened from the review so they are not offered as "old news"
/// again.
#[tauri::command]
pub async fn review_mark_opened(app: tauri::AppHandle, rel_paths: Vec<String>) {
    run_blocking(app, move |state| {
        crate::lock(&state.core).mark_review_opened(&rel_paths);
    })
    .await
}

/// Pushes one dormant note out of "旧事重提" for seven days (local only).
#[tauri::command]
pub async fn review_snooze(app: tauri::AppHandle, rel_path: String) {
    run_blocking(app, move |state| {
        crate::lock(&state.core).snooze_review_note(&rel_path);
    })
    .await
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

/// 待办到期提醒：弹一条系统通知，并记住它指向哪条便签。
///
/// The reminder rules live in the frontend (`todos.ts` parses the optional
/// `@YYYY-MM-DD` suffix and decides what may be quoted); this only draws the
/// toast and keeps the note path, so a click can open the note. Errors are
/// returned instead of ignored: a toast that never appeared must not be
/// recorded as "already reminded".
#[tauri::command]
pub fn notify_due_todo(
    app: tauri::AppHandle,
    rel_path: String,
    title: String,
    body: String,
) -> Result<(), String> {
    show_note_toast(&app, rel_path, title, body, "due-todo-open")
}

/// 手机剪藏系统通知：面板收起时提示收到新便签，点击后打开对应便签。
#[tauri::command]
pub fn notify_lan_capture(
    app: tauri::AppHandle,
    rel_path: String,
    title: String,
    body: String,
) -> Result<(), String> {
    show_note_toast(&app, rel_path, title, body, "lan-capture-open")
}

/// 保险箱状态：是否存在密码、是否已解锁。
#[tauri::command]
pub fn vault_status(state: State<'_, AppState>) -> VaultStatus {
    crate::lock(&state.core).vault_status()
}

/// 生成一枚恢复密钥。
///
/// The recovery key opens the vault when the master password is forgotten, so
/// it is offered at the moment the vault is created rather than buried in the
/// settings.
#[tauri::command]
pub fn vault_generate_recovery_key() -> String {
    crate::vault::crypto::generate_recovery_key()
}

/// Adds or replaces the recovery key on the currently unlocked vault.
///
/// Argon2id runs again, so this goes through `run_blocking` like the other
/// password operations.
#[tauri::command]
pub async fn vault_add_recovery_key(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    recovery_key: String,
) -> Result<(), String> {
    require_main(&window)?;
    let key = recovery_key.trim().to_owned();
    if key.is_empty() {
        return Err("恢复密钥不能为空".into());
    }
    run_blocking(app, move |state| {
        let key = zeroize::Zeroizing::new(key);
        // Argon2 derivations run on a detached snapshot, not under the global
        // Core lock (which would block every note command while they run).
        let mut scratch = crate::lock(&state.core).vault.snapshot();
        scratch
            .add_recovery_key(key.as_str())
            .map_err(vault_message)
    })
    .await
}

/// 首次设置主密码：创建 `vault.json` 并立即解锁。///
/// `recovery_key` is optional but strongly recommended: it wraps the same
/// master key, so a forgotten password no longer means permanent data loss.
#[tauri::command]
pub async fn vault_set_password(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    password: String,
    recovery_key: Option<String>,
) -> Result<(), String> {
    require_main(&window)?;
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(format!("主密码至少需要 {MIN_PASSWORD_LEN} 个字符"));
    }
    // Argon2id runs 64 MiB × 3 rounds; on the main thread it freezes the
    // panel, the tray and the hotkey for a noticeable moment.
    run_blocking(app, move |state| {
        let password = zeroize::Zeroizing::new(password);
        let recovery_key = recovery_key.map(zeroize::Zeroizing::new);
        let mut scratch = crate::lock(&state.core).vault.snapshot();
        let result = match recovery_key
            .as_ref()
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
        {
            Some(key) => scratch
                .configure_with_recovery(password.as_str(), key)
                .map_err(vault_message),
            None => scratch.configure(password.as_str()).map_err(vault_message),
        };
        result?;
        crate::lock(&state.core)
            .adopt_unlocked(scratch)
            .map_err(vault_message)?;
        crate::touch_activity(state);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn vault_unlock(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    password: String,
) -> Result<(), String> {
    require_main(&window)?;
    // Unlocking derives the key (slow) and then decrypts every note. Derive on
    // a fresh detached Vault so Argon2 does not hold the global Core lock;
    // only installing the unlocked vault + warming caches happens under it.
    let root = {
        let state = app.state::<AppState>();
        crate::lock(&state.root).clone()
    };
    run_blocking(app, move |state| {
        let password = zeroize::Zeroizing::new(password);
        let mut scratch = crate::vault::Vault::new(root);
        scratch.unlock(password.as_str()).map_err(vault_message)?;
        crate::lock(&state.core)
            .adopt_unlocked(scratch)
            .map_err(vault_message)?;
        crate::touch_activity(state);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn vault_lock(app: tauri::AppHandle) {
    // `Core::lock` drops the decrypted cache and checkpoints/truncates the
    // index WAL, which is disk I/O; keep it off the main thread.
    run_blocking(app.clone(), |state| crate::lock(&state.core).lock()).await;
    let state = app.state::<AppState>();
    // Locking the vault must also drop every role's in-memory key.
    crate::lock(&state.ai_session).clear();
    *crate::lock(&state.last_activity) = None;
    // The work window shows the same decrypted body; close it with the lock.
    crate::work::close(&app);
}

/// 修改主密码并**轮换 VMK**：新 VMK 需要重加密所有密文（便签、历史、
/// 回收站、附件、AI 密钥）。恢复密钥绑定时必须同时提供它，才能把新 VMK
/// 重新包给同一把恢复密钥；否则下一步用户忘了新密码就会永久丢数据。
#[tauri::command]
pub async fn vault_change_password(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    old_password: String,
    new_password: String,
    recovery_key: Option<String>,
) -> Result<(), String> {
    require_main(&window)?;
    if new_password.chars().count() < MIN_PASSWORD_LEN {
        return Err(format!("主密码至少需要 {MIN_PASSWORD_LEN} 个字符"));
    }
    // Argon2 derivations run on a detached snapshot off the Core lock; only
    // the re-encryption/commit phase holds it.
    run_blocking(app, move |state| {
        let old_password = zeroize::Zeroizing::new(old_password);
        let new_password = zeroize::Zeroizing::new(new_password);
        let recovery_key = recovery_key.map(zeroize::Zeroizing::new);
        let snapshot = crate::lock(&state.core).vault.snapshot();
        let plan = snapshot
            .prepare_rotation(
                old_password.as_str(),
                new_password.as_str(),
                recovery_key.as_ref().map(|key| key.as_str()),
            )
            .map_err(vault_message)?;
        match crate::lock(&state.core).apply_rotation(plan) {
            Ok(()) => {
                crate::touch_activity(state);
                Ok(())
            }
            Err(err) => {
                // Mixed old/new ciphertexts must not be served as if healthy:
                // lock the vault so the next unlock resumes from the journal.
                crate::lock(&state.core).lock();
                crate::lock(&state.ai_session).clear();
                Err(format!(
                    "密钥轮换未完成，保险箱已锁定；请重新解锁以自动恢复。{}",
                    vault_message(err)
                ))
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn encrypt_note(app: tauri::AppHandle, rel_path: String) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .encrypt_note(&rel_path)
            .map_err(to_message)
    })
    .await
}

#[tauri::command]
pub async fn decrypt_note(app: tauri::AppHandle, rel_path: String) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .decrypt_note(&rel_path)
            .map_err(to_message)
    })
    .await
}

/// 批量加密密钥类便签（需解锁）。
#[tauri::command]
pub async fn batch_encrypt(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Result<BatchResult, String> {
    require_main(&window)?;
    // Every note is re-encrypted; this is minutes of work on a big library.
    run_blocking(app, |state| {
        crate::lock(&state.core).batch_encrypt().map_err(to_message)
    })
    .await
}

/// 批量解密（需解锁）。
#[tauri::command]
pub async fn batch_decrypt(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Result<BatchResult, String> {
    require_main(&window)?;
    run_blocking(app, |state| {
        crate::lock(&state.core).batch_decrypt().map_err(to_message)
    })
    .await
}

/// Writes sensitive text to the clipboard and, when the setting is on, clears
/// it 30 seconds later if the content is still the text we wrote.
#[tauri::command]
pub fn copy_sensitive(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    text: String,
) -> Result<(), String> {
    require_main(&window)?;
    write_clipboard(&app, &text)?;

    let clear_enabled = crate::lock(&state.settings).clipboard_clear;
    if !clear_enabled || text.is_empty() {
        return Ok(());
    }

    std::thread::spawn(move || {
        use tauri_plugin_clipboard_manager::ClipboardExt;
        std::thread::sleep(CLIPBOARD_CLEAR_AFTER);
        let clipboard = app.clipboard();
        // On Windows the clipboard sequence number changes on every write by
        // any process. If it no longer matches, the user replaced the content
        // and we must leave it alone; if it still matches, the content is
        // still ours even when reading it back transiently fails.
        #[cfg(windows)]
        let initial_sequence = crate::clipboard::sequence_number();
        for attempt in 0..3 {
            #[cfg(windows)]
            if initial_sequence != 0 && crate::clipboard::sequence_number() != initial_sequence {
                return;
            }
            // On Err (clipboard briefly held open) fall through and retry.
            if let Ok(current) = clipboard.read_text() {
                if !crate::vault::timer::should_clear_clipboard(&text, &current) {
                    return;
                }
                if clipboard.clear().is_ok() {
                    return;
                }
            }
            if attempt < 2 {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
        // Last resort: on Windows, if the sequence is still the one we wrote,
        // clear conservatively even though read-back failed.
        #[cfg(windows)]
        if initial_sequence != 0 && crate::clipboard::sequence_number() == initial_sequence {
            let _ = clipboard.clear();
        }
    });
    Ok(())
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

#[tauri::command]
pub async fn duplicate_groups(app: tauri::AppHandle) -> Vec<DuplicateGroup> {
    run_blocking(app, |state| crate::lock(&state.core).duplicates()).await
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    crate::lock(&state.settings).clone()
}

/// 手机捕获状态：是否监听、当前地址、一次性配对码与已配对设备数。
#[tauri::command]
pub fn lan_status(state: State<'_, AppState>) -> crate::lan::LanStatus {
    match crate::lock(&state.lan).as_ref() {
        Some(server) => server.status(),
        None => crate::lan::LanStatus::off(),
    }
}

/// 换一枚新的配对码。已配对设备不受影响——这用来添加第二台手机，不是用来踢掉第一台。
#[tauri::command]
pub fn lan_new_pairing_code(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<crate::lan::LanStatus, String> {
    require_main(&window)?;
    let slot = crate::lock(&state.lan);
    let server = slot
        .as_ref()
        .ok_or_else(|| "手机捕获未开启 / LAN capture is off".to_string())?;
    server.new_pairing_code()
}

/// Kicks every paired device out (used when the user suspects a leaked token).
#[tauri::command]
pub fn lan_revoke_sessions(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<crate::lan::LanStatus, String> {
    require_main(&window)?;
    let slot = crate::lock(&state.lan);
    let server = slot
        .as_ref()
        .ok_or_else(|| "手机捕获未开启 / LAN capture is off".to_string())?;
    Ok(server.revoke_all_sessions())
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

#[tauri::command]
pub async fn save_settings(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    settings: AppSettings,
) -> Result<(), String> {
    require_main(&window)?;
    let state = app.state::<AppState>();
    // Serialize the whole read -> dialogs/hotkeys/LAN -> disk -> commit chain
    // with `init_data_dir` (and with another save that arrives concurrently).
    let _settings_guard = state.settings_op.lock().await;
    // The settings file could not be read at startup, so the in-memory copy is
    // defaults. Writing it back would destroy the user's real configuration.
    if state
        .settings_read_failed
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(
            "设置文件这次没能读出来（可能被杀毒软件或云盘占用），为避免覆盖原有配置，暂不保存。请重启应用后再改。".into(),
        );
    }
    let old = crate::lock(&state.settings).clone();

    // (old, new) for every hotkey combination that changed.
    let changed_hotkeys: Vec<(String, String)> = [
        (old.hotkey.clone(), settings.hotkey.clone()),
        (old.clip_hotkey.clone(), settings.clip_hotkey.clone()),
    ]
    .into_iter()
    .filter(|(old_key, new_key)| old_key != new_key)
    .collect();

    // Validate every new combination first: that is a pure string check, so a
    // typo fails before anything is released or claimed.
    for (_, new_key) in &changed_hotkeys {
        if !crate::hotkey::validate_shortcut(new_key) {
            return Err("热键格式无效：需包含修饰键（Ctrl/Alt/Shift/Super）和至少一个按键".into());
        }
    }

    // Release the old combinations before claiming the new ones. Registering
    // first is what makes a swap fail: the combination we are about to claim is
    // still held by our own process (Ctrl+Alt+N ⇄ Ctrl+Alt+C).
    let mut released: Vec<String> = Vec::new();
    for (old_key, _) in &changed_hotkeys {
        crate::hotkey::unregister(&app, old_key);
        released.push(old_key.clone());
    }

    // Claim the new ones; on any failure put the old registrations back so the
    // user is left exactly where they started.
    let restore = |released: &[String]| {
        for key in released {
            let _ = crate::hotkey::register(&app, key);
        }
    };
    let mut registered: Vec<String> = Vec::new();
    for (_, new_key) in &changed_hotkeys {
        if let Err(err) = crate::hotkey::register(&app, new_key) {
            for key in &registered {
                crate::hotkey::unregister(&app, key);
            }
            restore(&released);
            return Err(err);
        }
        registered.push(new_key.clone());
    }

    let autostart_changed = settings.autostart != old.autostart;
    if autostart_changed && let Err(err) = crate::set_autostart(&app, settings.autostart) {
        for key in &registered {
            crate::hotkey::unregister(&app, key);
        }
        restore(&released);
        return Err(err);
    }

    // A field-by-field merge: the frontend sends the whole settings object, so
    // a stale copy could silently rewrite `data_dir` or the outbound notice
    // acks. Those two are owned by dedicated commands (`init_data_dir` and
    // `ai_accept_notice`) and are never taken from this payload.
    let merged = merge_settings_payload(&old, settings.clone());
    // The renderer only knows two locales; a stale or crafted value must not
    // reach settings.json and then blank every label on the next start.
    let mut merged = merged;
    if !merged.locale.is_empty() && merged.locale != "zh" && merged.locale != "en" {
        merged.locale = if old.locale == "zh" || old.locale == "en" {
            old.locale.clone()
        } else {
            "zh".into()
        };
    }

    // The LAN page owns a socket: start it before persisting, so a failure (no
    // LAN address, port unavailable) leaves the setting off instead of claiming
    // a listener that does not exist.
    let lan_enabled = merged.lan_capture && !old.lan_capture;
    if lan_enabled && let Err(err) = crate::start_lan_capture(&app) {
        for key in &registered {
            crate::hotkey::unregister(&app, key);
        }
        restore(&released);
        if autostart_changed {
            let _ = crate::set_autostart(&app, old.autostart);
        }
        return Err(err);
    }

    // Writing settings.json touches the disk and may be held up by antivirus
    // or a cloud-sync mount, so it runs on a worker thread.
    let save_path = settings::settings_path();
    let to_save = merged.clone();
    let saved: Result<(), String> =
        match tauri::async_runtime::spawn_blocking(move || settings::save(&save_path, &to_save))
            .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(err.to_string()),
            Err(err) => {
                eprintln!("后台任务失败：{err}");
                Err(WORKER_FAILED.to_owned())
            }
        };
    if let Err(err) = saved {
        if lan_enabled {
            crate::stop_lan_capture(&app);
        }
        for key in &registered {
            crate::hotkey::unregister(&app, key);
        }
        restore(&released);
        if autostart_changed {
            let _ = crate::set_autostart(&app, old.autostart);
        }
        return Err(err);
    }

    // The old combinations are already released; nothing left to unregister.
    if autostart_changed {
        crate::set_autostart_checked(&app, settings.autostart);
    }
    // Turning the page off must release the port, not merely stop answering.
    if old.lan_capture && !merged.lan_capture {
        crate::stop_lan_capture(&app);
    }
    // The capture tracker consults this flag on every foreground event.
    crate::capture::set_capture_enabled(settings.capture_source);

    // The tray speaks the user's language: rebuild it when that changed.
    if merged.locale != old.locale {
        crate::refresh_tray(&app, merged.autostart, &merged.locale);
    }

    let edge_changed = settings.edge != old.edge;
    crate::lock(&state.core).set_filename_template(&merged.note_filename_template);
    *crate::lock(&state.settings) = merged.clone();

    // Window-affecting settings take effect immediately: always-on-top at once,
    // and a re-layout when the docked edge moved.
    if let Some(window) = app.get_webview_window("main") {
        // While the work window is open the panel stays non-topmost, or it
        // would float over the window the user is typing in. The stored value
        // is applied again when that window closes.
        if !crate::work::is_open(&app) {
            let _ = window.set_always_on_top(settings.always_on_top);
        }
        if edge_changed {
            let expanded = state.expanded.load(std::sync::atomic::Ordering::SeqCst);
            if let Err(err) = crate::window::apply(&window, expanded) {
                eprintln!("应用贴边方向失败：{err}");
            }
        }
    }
    Ok(())
}

/// The suggested first-run data directory: `文档/StickyNotes`.
#[tauri::command]
pub fn default_data_dir() -> Option<String> {
    dirs::document_dir().map(|dir| dir.join("StickyNotes").to_string_lossy().into_owned())
}

/// Counts `notes/*.md` under `path` without parsing them.
///
/// Runs off the UI thread: the folder may be a network/cloud path where a
/// directory listing takes seconds.
#[tauri::command]
pub async fn scan_data_dir(path: String) -> ScanResult {
    tauri::async_runtime::spawn_blocking(move || crate::core::scan(std::path::Path::new(&path)))
        .await
        .unwrap_or(ScanResult { note_count: 0 })
}

/// Re-reads every note file and reports the ones that could not be read.
///
/// A cloud drive that keeps files online-only leaves placeholders on disk; the
/// store skips them instead of failing, so without this the panel would show a
/// short list and the user would reasonably conclude their notes were deleted.
#[tauri::command]
pub async fn scan_health(app: tauri::AppHandle) -> ScanHealthDto {
    // Re-reads every note file; a big library on a cloud drive would freeze
    // the panel if this ran on the UI thread.
    run_blocking(app, |state| crate::lock(&state.core).health()).await
}

/// Cached health snapshot, refreshed by startup/index reconciliation. Cheap
/// enough for ordinary list refreshes; `scan_health` is the explicit reread.
#[tauri::command]
pub fn health_snapshot(state: State<'_, AppState>) -> ScanHealthDto {
    crate::lock(&state.core).health_snapshot()
}

/// Rebuilds the SQLite index from the note files.
///
/// The index is a cache: if it cannot be read, rebuilding it from `notes/*.md`
/// restores search, duplicates and the timeline without touching any content.
#[tauri::command]
pub async fn rebuild_index(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Result<ScanHealthDto, String> {
    require_main(&window)?;
    // Reads every note file from disk, in chunks, with the core lock released
    // between chunks. A save/delete that lands mid-scan bumps the write epoch;
    // the scan is then retried (or dropped) instead of overwriting newer rows.
    Ok(run_blocking(app, |state| {
        for _ in 0..REBUILD_ATTEMPTS {
            let (store, root, epoch) = {
                let core = crate::lock(&state.core);
                if !core.can_rebuild(true) {
                    return core.health_snapshot();
                }
                (
                    core.store.clone(),
                    core.store.root().to_path_buf(),
                    core.write_epoch(),
                )
            };
            let mut scan = crate::core::RebuildScan::new();
            for chunk in store.note_files().chunks(REBUILD_CHUNK_ROWS) {
                for rel in chunk {
                    match store.load_for_scan(rel) {
                        Ok(loaded) => scan.push_loaded(loaded),
                        Err(skipped) => scan.push_skipped(skipped),
                    }
                }
                std::thread::yield_now();
            }
            let mut core = crate::lock(&state.core);
            if core.store.root() != root.as_path() || !core.can_rebuild(true) {
                // The data root changed or vanished while scanning; keep the
                // index that belongs to the current root.
                return core.health_snapshot();
            }
            if core.write_epoch() != epoch {
                // A write landed during the scan; retry so its newer row is
                // not replaced by the snapshot we just read.
                drop(core);
                continue;
            }
            core.finish_rebuild_scan(scan, true);
            return core.health_snapshot();
        }
        crate::lock(&state.core).health_snapshot()
    })
    .await)
}

/// Scans `<dataRoot>/inbox/` once and converts stable plaintext files to notes.
///
/// The startup scan and the watcher run the same sweep; this is the manual
/// "import now" entry point. Files that are rejected stay in the inbox and are
/// reported in `issues` instead of being deleted.
#[tauri::command]
pub async fn import_inbox(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Result<crate::core::InboxImportReport, String> {
    require_main(&window)?;
    let report = run_blocking(app.clone(), |state| {
        crate::lock(&state.core).import_inbox(crate::core::INBOX_STABLE_AGE)
    })
    .await;
    if report.imported > 0 {
        // New notes must show up without waiting for the debounced watcher.
        let _ = app.emit("notes-changed", ());
    }
    if report.deferred > 0 {
        crate::schedule_inbox_retry(app, 1);
    }
    Ok(report)
}

/// Reports what importing from the Windows Sticky Notes app would do.
/// Writes nothing.
#[tauri::command]
pub async fn snt_probe(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    db_path: Option<String>,
) -> Result<crate::import::snt::SntProbe, String> {
    require_main(&window)?;
    run_blocking(app, move |state| {
        let core = crate::lock(&state.core);
        crate::import::snt::probe(&core, db_path.as_deref().map(std::path::Path::new))
            .map_err(to_message)
    })
    .await
}

/// Imports the notes from the Windows Sticky Notes app.
///
/// Read-only on the source database, idempotent across repeats, and the only
/// thing it writes is new Markdown notes under the current data directory.
#[tauri::command]
pub async fn snt_import(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    db_path: Option<String>,
) -> Result<crate::import::snt::SntImportReport, String> {
    require_main(&window)?;
    // Copies the source database and writes a note per row.
    let report = run_blocking(app.clone(), move |state| {
        let mut core = crate::lock(&state.core);
        crate::import::snt::import(&mut core, db_path.as_deref().map(std::path::Path::new))
            .map_err(to_message)
    })
    .await?;
    // New notes must show up without waiting for the debounced watcher.
    let _ = app.emit("notes-changed", ());
    Ok(report)
}

/// Switches the live data directory.
///
/// `mode` is `"use"` (point the app at `path` as-is) or `"migrate"` (copy the
/// current notes and attachments into `path` first; the old directory is kept).
/// The settings file, the open `Core`, the root watched for external changes
/// and the asset-protocol scope all follow the new directory.
///
/// Async so a large migration copy runs off the main thread.
#[tauri::command]
pub async fn init_data_dir(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    path: String,
    mode: String,
) -> Result<ScanResult, String> {
    require_main(&window)?;
    // One settings/root mutation at a time: an overlapping `save_settings`
    // would otherwise commit its stale `data_dir` over the new root.
    let _settings_guard = state.settings_op.lock().await;
    let raw = path.trim();
    if raw.is_empty() {
        return Err("数据目录不能为空".into());
    }
    if state
        .settings_read_failed
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(
            "设置文件这次没能读出来（可能被杀毒软件或云盘占用），为避免覆盖原有配置，暂不切换目录。请重启应用后再试。".into(),
        );
    }
    let target = PathBuf::from(raw);
    std::fs::create_dir_all(&target).map_err(|err| format!("创建数据目录失败：{err}"))?;

    match mode.as_str() {
        "use" => {}
        "migrate" => {
            let current = crate::lock(&state.root).clone();
            // Copying a directory into itself (or into its own subdirectory)
            // recurses until the disk fills up.
            if same_or_inside(&current, &target) {
                return Err("不能把数据目录迁移到它自己或它的子目录里".into());
            }
            let target_for_copy = target.clone();
            let foreign = run_blocking(app.clone(), move |state| {
                let core = crate::lock(&state.core);
                match core.store.has_foreign_vault(&target_for_copy) {
                    // Copying ciphertext into a directory with another master
                    // key would make those notes permanently unreadable.
                    Ok(true) => Ok(true),
                    Ok(false) => core
                        .store
                        .copy_store_to(&target_for_copy)
                        .map(|_| false)
                        .map_err(|err| format!("迁移便签失败：{err}")),
                    // An unreadable vault config is not evidence that there is
                    // no conflict; refuse rather than risk bricking ciphertext.
                    Err(err) => Err(format!("检查目标保险箱失败：{err}")),
                }
            })
            .await?;
            if foreign {
                return Err(
                    "目标目录已有另一套保险箱密码，不能直接合并迁移；请先解密全部便签或换一个空目录".into(),
                );
            }
        }
        other => return Err(format!("未知的数据目录模式：{other}")),
    }

    // Persist first, then switch. If the switch fails, restore the old
    // settings so the next launch does not point at a directory the core never
    // managed to open.
    let old = crate::lock(&state.settings).clone();
    let mut next = old.clone();
    next.data_dir = Some(target.to_string_lossy().into_owned());
    settings::save(&settings::settings_path(), &next).map_err(|err| err.to_string())?;

    if let Err(err) = crate::lock(&state.core).switch_root(&target, &crate::index_path()) {
        let _ = settings::save(&settings::settings_path(), &old);
        return Err(to_message(err));
    }

    let previous_root = crate::lock(&state.root).clone();
    *crate::lock(&state.settings) = next;
    *crate::lock(&state.root) = target.clone();
    // A new data root brings a fresh, locked Vault; every role's key belonged
    // to the previous root (and vault), so none may survive the switch.
    crate::lock(&state.ai_session).clear();
    // 与 vault_lock 一致地收尾：关闭仍显示旧库明文的工作窗、重置活动计时，并通知
    // 前端已锁定。不能依赖前端 switchDataDir 返回后再 closeWorkWindow 的顺序——
    // 后续步骤异常或新增调用入口都会留下旧库明文窗口（C2）。
    *crate::lock(&state.last_activity) = None;
    crate::work::close(&app);
    let _ = app.emit("vault-locked", ());

    // `attachments/...` under the new root must be readable by the asset
    // protocol, and nothing outside `attachments/` should be exposed.
    let old_attachments = previous_root.join("attachments");
    let new_attachments = target.join("attachments");
    if old_attachments != new_attachments {
        let _ = app
            .asset_protocol_scope()
            .forbid_directory(&old_attachments, true);
    }
    let _ = std::fs::create_dir_all(&new_attachments);
    if let Err(err) = app
        .asset_protocol_scope()
        .allow_directory(&new_attachments, true)
    {
        eprintln!("允许附件目录访问失败：{err}");
    }

    crate::watch_root(&app, target.clone());
    // The listener belongs to a data root: tear it down (closing the port and
    // invalidating every token issued for the old root) and rebind for the new
    // one with a fresh one-time code.
    if crate::lock(&state.settings).lan_capture {
        crate::stop_lan_capture(&app);
        if let Err(err) = crate::start_lan_capture(&app) {
            eprintln!("手机捕获未能在新数据目录上重启：{err}");
        }
    }
    // The new root may already hold pending inbox files (for example a
    // migration copied them). The watcher only sees future changes, so sweep
    // once now; anything still being written is retried.
    let inbox_report = {
        let mut core = crate::lock(&state.core);
        core.import_inbox(crate::core::INBOX_STABLE_AGE)
    };
    for issue in &inbox_report.issues {
        eprintln!("inbox 未导入 {}：{}", issue.file, issue.reason);
    }
    if inbox_report.deferred > 0 {
        crate::schedule_inbox_retry(app.clone(), 1);
    }
    let _ = app.emit("notes-changed", ());

    Ok(crate::core::scan(&target))
}

/// Called by the frontend when the editor could not be flushed on quit: keep
/// the process alive so the user can retry the save instead of losing edits.
#[tauri::command]
pub fn cancel_quit(state: State<'_, AppState>) {
    state
        .quit_cancelled
        .store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Called by the frontend once unsaved editor edits have flushed after a tray
/// `quit-requested` event.
#[tauri::command]
pub fn finish_quit(app: tauri::AppHandle) {
    // Close the LAN page first: the port is an outward-facing surface, and the
    // process is about to disappear.
    crate::stop_lan_capture(&app);
    // Stop the foreground tracker before the process goes away: its thread is
    // parked in a message loop, and WM_QUIT lets it unhook the WinEvent hook.
    crate::capture::stop_tracker();
    app.exit(0);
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
            ai: settings::AiSettings {
                notice_acks: vec![accepted.clone()],
                notice_ack_for: Some(accepted.clone()),
                ..Default::default()
            },
            ..Default::default()
        };
        let incoming = AppSettings {
            data_dir: Some("D:/new".into()),
            ai: settings::AiSettings {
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
