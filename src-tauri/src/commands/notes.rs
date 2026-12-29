use super::*;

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
    // 闭包要拿走 `rel_path`，而「最近使用」还要用它：在闭包外克隆一份。
    let target = rel_path.clone();
    let record = run_blocking(app.clone(), move |state| {
        crate::lock(&state.core).get(&target).map_err(to_message)
    })
    .await;
    if record.is_ok() {
        // 「最近使用」：打开过就算用过。查找窗靠它把常用便签放在最上面。
        let state = app.state::<AppState>();
        let mut guard = crate::lock(&state.recent_notes);
        guard.retain(|item| item != &rel_path);
        guard.insert(0, rel_path.clone());
        guard.truncate(RECENT_NOTES_LIMIT);
    }
    record
}

/// 最近打开过的便签（新的在前）。
///
/// 只返回摘要，不返回正文——查找窗要的是「哪几条」，不是「哪几条的内容」。
#[tauri::command]
pub async fn recent_notes(app: tauri::AppHandle) -> Vec<NoteSummary> {
    run_blocking(app, |state| {
        let recent = crate::lock(&state.recent_notes).clone();
        let core = crate::lock(&state.core);
        let mut items = Vec::new();
        for rel_path in recent {
            let Some(record) = core.get(&rel_path).ok() else {
                continue;
            };
            items.push(core.summary_of(&record));
        }
        items
    })
    .await
}

/// 「最近使用」最多留多少条。
const RECENT_NOTES_LIMIT: usize = 20;

/// 显式揭示一条「归类为密钥但未加密」的便签的摘要。
///
/// 列表与时间线对这类便签只显示遮罩，正文留在文件里；这里是用户点
/// 「显示原文」后按需取回的那一份。只取摘要长度，不返回整篇正文。
#[tauri::command]
pub async fn reveal_secret_preview(
    app: tauri::AppHandle,
    rel_path: String,
) -> Result<String, String> {
    // 便签 id 先算出来：审计要用它，而 `rel_path` 会被移进工作线程。
    let note_id = rel_path
        .rsplit('/')
        .next()
        .map(|name| name.trim_end_matches(".md").to_owned());
    let preview = run_blocking(app, move |state| {
        crate::lock(&state.core)
            .reveal_secret_preview(&rel_path)
            .map_err(to_message)
    })
    .await;
    if preview.is_ok() {
        // 只记「哪条便签被揭示了」，用便签 id 而不是路径或标题：路径会
        // 泄出文件夹结构，标题是内容。
        crate::audit::record("secret.reveal", note_id.as_deref());
    }
    preview
}

/// Foreground source for a brand-new note, when capture is enabled.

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

/// Creates a note from one of the built-in credential templates (login, API
/// key, bank card, ID document). Encrypted before the first write whenever the
/// vault is unlocked; otherwise stored as a masked plaintext secret.
#[tauri::command]
pub async fn create_template_note(
    app: tauri::AppHandle,
    template: String,
    body: String,
) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .create_template(&body, &template)
            .map_err(to_message)
    })
    .await
}

/// The favicon of a login card's site as a cached `data:` URL, or `None`
/// when the site has no usable icon or cannot be reached.
#[tauri::command]
pub async fn site_icon(url: String) -> Option<String> {
    crate::site_icon::fetch_site_icon(&url).await
}

/// A concise preview of a web page (site name, title, description, icon) for
/// link cards, fetched and cached by the backend.
#[tauri::command]
pub async fn link_preview(url: String) -> Option<crate::site_icon::LinkPreview> {
    crate::site_icon::fetch_link_preview(&url).await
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
