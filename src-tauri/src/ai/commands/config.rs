use super::*;

/// Records the user's outbound consent for one role's **current** endpoint.
///
/// The fingerprint is computed here from the configured provider and base URL,
/// never taken from the caller: a frontend bug or injected script must not be
/// able to pre-ack a destination the user never saw. `save_settings` therefore
/// keeps refusing to write `notice_acks`; this command is the only writer.
#[tauri::command]
pub async fn ai_accept_notice(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    role: Option<String>,
) -> Result<AiStatus, String> {
    crate::commands::require_main(&window)?;
    // Serialize the read-modify-write of settings.json with `save_settings`
    // and `init_data_dir`: an ack saved from a stale snapshot would otherwise
    // undo a concurrent data_dir/notice change.
    let _settings_guard = state.settings_op.lock().await;
    let role = parse_role(role)?;
    let kind = match role.as_str() {
        "embedding" => AiRoleKind::Embedding,
        "fast" => AiRoleKind::Fast,
        _ => AiRoleKind::Chat,
    };
    let ai = current_settings(&state);
    let cfg = ai.role(kind).ok_or_else(|| MODEL_HINT.to_string())?;
    let fingerprint = crate::settings::notice_fingerprint(&cfg.provider, &cfg.base_url);

    let mut next = crate::lock(&state.settings).clone();
    if !record_notice_ack(&mut next.ai, &fingerprint) {
        return Ok(status(&state));
    }
    // Same guard as `save_settings`: a settings file that could not be read at
    // startup must not be overwritten with defaults.
    if state
        .settings_read_failed
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(
            "设置文件这次没能读出来（可能被杀毒软件或云盘占用），为避免覆盖原有配置，暂不保存。请重启应用后再改。".into(),
        );
    }
    crate::settings::save(&crate::settings::settings_path(), &next)
        .map_err(|err| format!("保存外发同意失败：{err}"))?;
    *crate::lock(&state.settings) = next;
    Ok(status(&state))
}

/// 保存某个角色的 API key。密钥与该角色*当前*的 `provider` + `base_url`
/// 绑定；`remember` 需要已配置且解锁的保险箱，否则只留在本次会话的内存里。
#[tauri::command]
pub async fn ai_set_key(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    role: Option<String>,
    key: String,
    remember: bool,
) -> Result<AiStatus, String> {
    crate::commands::require_main(&window)?;
    let role = parse_role(role)?;
    // Saving the stored key encrypts and writes ai.json.enc (disk I/O), so the
    // whole read-modify-write runs on a worker thread.
    crate::commands::run_blocking(app, move |state| {
        let ai = current_settings(state);
        if role_uses_chat(&ai, &role) {
            return Err(USE_CHAT_HINT.into());
        }
        let (provider, base_url) = role_endpoint(&ai, &role);
        let key = zeroize::Zeroizing::new(key);
        let secret = key.trim();
        if secret.is_empty() {
            if !keyless(&provider) {
                return Err("请输入 API key".into());
            }
            // 无需密钥的服务商（Ollama / 自定义）：空 key 等同“不使用密钥”。只清
            // 该角色的会话副本；remember 时连同落盘副本一起清掉。
            crate::lock(&state.ai_session).remove(&role);
            if remember {
                let root = crate::lock(&state.root).clone();
                {
                    let core = crate::lock(&state.core);
                    if !core.vault.is_configured() || !core.vault.is_unlocked() {
                        return Err(REMEMBER_HINT.into());
                    }
                    ai_config::clear_stored(&root, &core.vault, &role)
                        .map_err(|err| format!("清除 AI 密钥失败：{err}"))?;
                }
            }
            return Ok(status(state));
        }
        let ai_key = AiKey {
            provider,
            base_url: normalize_base_url(&base_url),
            api_key: zeroize::Zeroizing::new(secret.to_string()),
        };

        if remember {
            let root = crate::lock(&state.root).clone();
            let core = crate::lock(&state.core);
            if !core.vault.is_configured() || !core.vault.is_unlocked() {
                return Err(REMEMBER_HINT.into());
            }
            ai_config::save_stored(&root, &core.vault, &role, &ai_key)
                .map_err(|err| err.to_string())?;
            drop(core);
            // The key now lives on disk; drop any older session copy so requests
            // immediately use the newly saved key.
            crate::lock(&state.ai_session).remove(&role);
        } else {
            crate::lock(&state.ai_session).insert(role, ai_key);
        }

        Ok(status(state))
    })
    .await
}

/// 清空某个角色的会话密钥与落盘密钥。
#[tauri::command]
pub async fn ai_clear_key(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    role: Option<String>,
) -> Result<(), String> {
    crate::commands::require_main(&window)?;
    let role = parse_role(role)?;
    // Removing the stored key rewrites ai.json.enc on disk.
    crate::commands::run_blocking(app, move |state| {
        crate::lock(&state.ai_session).remove(&role);
        let root = crate::lock(&state.root).clone();
        let core = crate::lock(&state.core);
        ai_config::clear_stored(&root, &core.vault, &role).map_err(|err| match err {
            ai_config::AiKeyError::Locked => "保险箱已锁定".into(),
            other => format!("清除 AI 密钥失败：{other}"),
        })
    })
    .await
}

/// 用当前配置发一条 “ping” 验证连接，返回模型回复。
#[tauri::command]
pub async fn ai_test(state: State<'_, AppState>) -> Result<String, String> {
    // 同步块内复制全部所需数据并释放锁，之后才 await。
    let (cfg, key) = {
        let ai = current_settings(&state);
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        (cfg, key)
    };

    let messages = vec![ChatMessage::text("user", "ping")];
    let api_key = key
        .as_ref()
        .map(|key| key.api_key.as_str())
        .filter(|secret| !secret.is_empty());
    let reply = client::chat(client::ChatParams {
        base_url: &cfg.base_url,
        model: &cfg.model,
        api_key,
        messages: &messages,
        temperature: 0.2,
        // 16 个 token 不够：思考型模型（deepseek-flash 等）会把预算全花在
        // `reasoning_content` 上，正文为空，测试连接被误判成“格式无效”。
        max_tokens: 512,
        tools: None,
        disable_thinking: false,
        extra_body: &[],
    })
    .await
    .map_err(|err| err.to_string())?;
    Ok(reply.content)
}
