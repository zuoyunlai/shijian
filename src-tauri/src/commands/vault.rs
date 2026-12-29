use super::*;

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
    let result = run_blocking(app, move |state| {
        let password = zeroize::Zeroizing::new(password);
        let mut scratch = crate::vault::Vault::new(root);
        scratch.unlock(password.as_str()).map_err(vault_message)?;
        crate::lock(&state.core)
            .adopt_unlocked(scratch)
            .map_err(vault_message)?;
        crate::touch_activity(state);
        Ok(())
    })
    .await;
    if result.is_ok() {
        // 审计只记「保险箱被打开了」，不记密码，也不记它解开了哪些便签。
        crate::audit::record("vault.unlock", None);
    }
    result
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
    crate::audit::record("vault.lock", None);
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
