//! AI 命令：状态、密钥生命周期与连接测试。
//!
//! 异步命令的锁纪律：`std::sync::MutexGuard` 只在同步块内短暂持有，取完
//! `AiSettings` / `AiKey` 等所需数据就释放，绝不跨 `.await`。

use serde::Serialize;
use tauri::State;

use super::client::{self, AiError, ChatMessage};
use super::config::{self, AiKey, normalize_base_url};
use crate::AppState;
use crate::settings::AiSettings;

const REMEMBER_HINT: &str = "请先设置并解锁保险箱，或选择仅本次会话使用";

/// Settings 界面看到的 AI 状态。`key_state` 为 `session` / `stored` /
/// `locked` / `none`。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiStatus {
    pub enabled: bool,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub allow_encrypted: bool,
    pub key_state: String,
    pub ready: bool,
    pub vault_locked: bool,
}

fn current_settings(state: &AppState) -> AiSettings {
    state.settings.lock().unwrap().ai.clone()
}

fn session_key(state: &AppState) -> Option<AiKey> {
    state.ai_session.lock().unwrap().clone()
}

/// 配置过保险箱但当前锁定才算“锁定”：从未配置的保险箱不算。
fn vault_locked(state: &AppState) -> bool {
    let core = state.core.lock().unwrap();
    core.vault.is_configured() && !core.vault.is_unlocked()
}

fn key_state(state: &AppState, vault_locked: bool) -> String {
    if session_key(state).is_some() {
        return "session".into();
    }
    let root = state.root.lock().unwrap().clone();
    let core = state.core.lock().unwrap();
    if vault_locked {
        // 锁定状态下无法解密；只有确有落盘密钥时才提示“已锁定”。
        return if root.join(config::AI_FILE).exists() {
            "locked".into()
        } else {
            "none".into()
        };
    }
    if core.vault.is_unlocked() && matches!(config::load_stored(&root, &core.vault), Ok(Some(_))) {
        return "stored".into();
    }
    "none".into()
}

fn status(state: &AppState) -> AiStatus {
    let ai = current_settings(state);
    let vault_locked = vault_locked(state);
    let key_state = key_state(state, vault_locked);
    let ready = ai.enabled
        && !vault_locked
        && !ai.model.trim().is_empty()
        && (ai.provider == "ollama" || matches!(key_state.as_str(), "stored" | "session"));
    AiStatus {
        enabled: ai.enabled,
        provider: ai.provider,
        base_url: ai.base_url,
        model: ai.model,
        allow_encrypted: ai.allow_encrypted,
        key_state,
        ready,
        vault_locked,
    }
}

#[tauri::command]
pub fn ai_status(state: State<'_, AppState>) -> AiStatus {
    status(&state)
}

/// 保存 API key。密钥与*当前*的 `provider` + `base_url` 绑定；`remember`
/// 需要已配置且解锁的保险箱，否则只留在本次会话的内存里。
#[tauri::command]
pub fn ai_set_key(
    state: State<'_, AppState>,
    key: String,
    remember: bool,
) -> Result<AiStatus, String> {
    let ai = current_settings(&state);
    let secret = key.trim();
    if secret.is_empty() {
        return Err("请输入 API key".into());
    }
    let ai_key = AiKey {
        provider: ai.provider.clone(),
        base_url: normalize_base_url(&ai.base_url),
        api_key: secret.to_string(),
    };

    if remember {
        let root = state.root.lock().unwrap().clone();
        let core = state.core.lock().unwrap();
        if !core.vault.is_configured() || !core.vault.is_unlocked() {
            return Err(REMEMBER_HINT.into());
        }
        config::save_stored(&root, &core.vault, &ai_key).map_err(|err| err.to_string())?;
        drop(core);
        *state.ai_session.lock().unwrap() = None;
    } else {
        *state.ai_session.lock().unwrap() = Some(ai_key);
    }

    Ok(status(&state))
}

/// 清空会话密钥与落盘密钥。
#[tauri::command]
pub fn ai_clear_key(state: State<'_, AppState>) -> Result<(), String> {
    *state.ai_session.lock().unwrap() = None;
    let root = state.root.lock().unwrap().clone();
    config::clear_stored(&root).map_err(|err| format!("清除 AI 密钥失败：{err}"))
}

/// 解析当前可用的 key：会话优先，其次落盘；Ollama 允许没有 key。
/// 返回的 key 必须仍与当前 `provider` + `base_url` 绑定。
fn resolve_key(state: &AppState, ai: &AiSettings) -> Result<Option<AiKey>, String> {
    let key = match session_key(state) {
        Some(key) => Some(key),
        None => {
            let root = state.root.lock().unwrap().clone();
            let core = state.core.lock().unwrap();
            if core.vault.is_configured() && !core.vault.is_unlocked() {
                if root.join(config::AI_FILE).exists() {
                    return Err(AiError::Locked.to_string());
                }
                None
            } else if core.vault.is_unlocked() {
                config::load_stored(&root, &core.vault).map_err(|err| err.to_string())?
            } else {
                None
            }
        }
    };

    match key {
        Some(key) if !key.matches(&ai.provider, &ai.base_url) => {
            Err(AiError::ProviderMismatch.to_string())
        }
        Some(key) => Ok(Some(key)),
        None if ai.provider == "ollama" => Ok(None),
        None => Err(AiError::NoKey.to_string()),
    }
}

/// 用当前配置发一条 “ping” 验证连接，返回模型回复。
#[tauri::command]
pub async fn ai_test(state: State<'_, AppState>) -> Result<String, String> {
    // 同步块内复制全部所需数据并释放锁，之后才 await。
    let (ai, key) = {
        let ai = current_settings(&state);
        let key = resolve_key(&state, &ai)?;
        (ai, key)
    };

    let messages = vec![ChatMessage {
        role: "user".into(),
        content: "ping".into(),
    }];
    let reply = client::chat(
        &ai.provider,
        &ai.base_url,
        &ai.model,
        key.as_ref().map(|key| key.api_key.as_str()),
        &messages,
        0.2,
        16,
    )
    .await
    .map_err(|err| err.to_string())?;
    Ok(reply.content)
}
