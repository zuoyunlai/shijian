use super::*;

#[tauri::command]
pub async fn duplicate_groups(app: tauri::AppHandle) -> Vec<DuplicateGroup> {
    run_blocking(app, |state| crate::lock(&state.core).duplicates()).await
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
    app_settings::save(&app_settings::settings_path(), &next).map_err(|err| err.to_string())?;

    if let Err(err) = crate::lock(&state.core).switch_root(&target, &crate::index_path()) {
        let _ = app_settings::save(&app_settings::settings_path(), &old);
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
