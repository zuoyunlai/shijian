//! AI 命令：状态、密钥生命周期与连接测试。
//!
//! 异步命令的锁纪律：`std::sync::MutexGuard` 只在同步块内短暂持有，取完
//! `AiSettings` / `AiKey` 等所需数据就释放，绝不跨 `.await`。

use serde::Serialize;
use tauri::State;

use super::client::{self, AiError, ChatMessage, Usage};
use super::config::{self, AiKey, normalize_base_url};
use super::context::{self, ContextBundle};
use super::prompt::{self, OrganizeResult};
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

/// 对话回复，附带上下文组装时的跳过/截断统计。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiReply {
    pub content: String,
    pub usage: Option<Usage>,
    pub skipped_locked: usize,
    pub skipped_encrypted: usize,
    pub truncated: bool,
}

/// 整理回复：解析成功给出结构化结果，失败只返回原始文本。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeReply {
    pub result: Option<OrganizeResult>,
    pub raw: String,
}

/// 待办回复：解析失败时 `todos` 为空，仍返回原始文本。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodosReply {
    pub todos: Vec<String>,
    pub raw: String,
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

/// 纯函数：锁定优先于会话密钥。锁事件会丢弃内存密钥，任何残留都不得再算作
/// 可用状态。
fn key_state_for(session: bool, vault_locked: bool, has_stored: bool) -> &'static str {
    if vault_locked {
        "locked"
    } else if session {
        "session"
    } else if has_stored {
        "stored"
    } else {
        "none"
    }
}

/// 保险箱锁定时会话密钥即失效，不能用于任何请求。
fn can_use_session(vault_locked: bool) -> bool {
    !vault_locked
}

/// 本地或自定义接口通常不需要密钥：这些服务商允许空 key。
fn keyless(provider: &str) -> bool {
    matches!(provider, "ollama" | "custom")
}

fn key_state(state: &AppState, vault_locked: bool) -> String {
    let session = can_use_session(vault_locked) && session_key(state).is_some();
    let has_stored = if vault_locked {
        false
    } else {
        let root = state.root.lock().unwrap().clone();
        let core = state.core.lock().unwrap();
        core.vault.is_unlocked() && matches!(config::load_stored(&root, &core.vault), Ok(Some(_)))
    };
    key_state_for(session, vault_locked, has_stored).into()
}

fn status(state: &AppState) -> AiStatus {
    let ai = current_settings(state);
    let vault_locked = vault_locked(state);
    let key_state = key_state(state, vault_locked);
    let ready = ai.enabled
        && !vault_locked
        && !ai.model.trim().is_empty()
        && (keyless(&ai.provider) || matches!(key_state.as_str(), "stored" | "session"));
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
        if !keyless(&ai.provider) {
            return Err("请输入 API key".into());
        }
        // 无需密钥的服务商（Ollama / 自定义）：空 key 等同“不使用密钥”。只清
        // 会话副本；remember 时连同落盘副本一起清掉，不留下无意义的空密钥。
        state.ai_session.lock().unwrap().take();
        if remember {
            let root = state.root.lock().unwrap().clone();
            config::clear_stored(&root).map_err(|err| format!("清除 AI 密钥失败：{err}"))?;
        }
        return Ok(status(&state));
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

/// 解析当前可用的 key：会话优先，其次落盘；无需密钥的服务商允许没有 key。
/// 返回的 key 必须仍与当前 `provider` + `base_url` 绑定。
fn resolve_key(state: &AppState, ai: &AiSettings) -> Result<Option<AiKey>, String> {
    // 锁定优先：会话密钥在锁定时必须失效，即使清空逻辑尚未执行也不能使用。
    let locked = vault_locked(state);
    if !can_use_session(locked) {
        return Err(AiError::Locked.to_string());
    }

    let key = match session_key(state) {
        Some(key) => Some(key),
        None => {
            let root = state.root.lock().unwrap().clone();
            let core = state.core.lock().unwrap();
            if core.vault.is_configured() && !core.vault.is_unlocked() {
                return Err(AiError::Locked.to_string());
            }
            if core.vault.is_unlocked() {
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
        None if keyless(&ai.provider) => Ok(None),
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
    let api_key = key
        .as_ref()
        .map(|key| key.api_key.as_str())
        .filter(|secret| !secret.is_empty());
    let reply = client::chat(
        &ai.provider,
        &ai.base_url,
        &ai.model,
        api_key,
        &messages,
        0.2,
        16,
    )
    .await
    .map_err(|err| err.to_string())?;
    Ok(reply.content)
}

/// 单条便签没有任何内容进入上下文时，按原因给出可读错误。
fn single_note_error(bundle: &ContextBundle) -> String {
    if bundle.skipped_locked > 0 {
        "保险箱已锁定，无法使用该便签作为上下文".into()
    } else if bundle.skipped_encrypted > 0 {
        "该便签已加密；如需发送，请在设置中允许 AI 处理加密便签".into()
    } else {
        "便签内容为空".into()
    }
}

const DISABLED_HINT: &str = "AI 已关闭，请先在设置中启用";

/// 命令层兜底：AI 关闭时不得发起任何请求。`ai_test` 不受此限制——测试连接
/// 本身就是配置步骤，允许在启用前执行。
fn require_enabled(ai: &AiSettings) -> Result<(), String> {
    if ai.enabled {
        Ok(())
    } else {
        Err(DISABLED_HINT.into())
    }
}

/// 调用聊天接口，`api_key` 为空（如 Ollama）时不带鉴权头。
async fn send_chat(
    ai: &AiSettings,
    key: &Option<AiKey>,
    messages: &[ChatMessage],
    temperature: f32,
    max_tokens: u32,
) -> Result<client::ChatReply, String> {
    let api_key = key
        .as_ref()
        .map(|key| key.api_key.as_str())
        .filter(|secret| !secret.is_empty());
    client::chat(
        &ai.provider,
        &ai.base_url,
        &ai.model,
        api_key,
        messages,
        temperature,
        max_tokens,
    )
    .await
    .map_err(|err| err.to_string())
}

/// 基于选中的便签进行多轮对话。客户端传入的 `system` 消息会被丢弃，统一用
/// 服务端构造的系统提示，防止绕过“只依据便签回答”的约束。
#[tauri::command]
pub async fn ai_chat(
    state: State<'_, AppState>,
    messages: Vec<ChatMessage>,
    rel_paths: Vec<String>,
) -> Result<AiReply, String> {
    // 同步块内复制 settings/key 并组装上下文，所有 guard 在此释放后再 await。
    let (ai, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let key = resolve_key(&state, &ai)?;
        let bundle = {
            let core = state.core.lock().unwrap();
            context::build_context(&core, &rel_paths, ai.allow_encrypted)
        };
        (ai, key, bundle)
    };

    if rel_paths.len() == 1 && bundle.notes.is_empty() {
        return Err(single_note_error(&bundle));
    }

    let mut request = Vec::with_capacity(messages.len() + 1);
    request.push(context::system_message(&bundle));
    request.extend(
        messages
            .into_iter()
            .filter(|message| message.role != "system"),
    );

    let reply = send_chat(&ai, &key, &request, 0.5, 1024).await?;
    Ok(AiReply {
        content: reply.content,
        usage: reply.usage,
        skipped_locked: bundle.skipped_locked,
        skipped_encrypted: bundle.skipped_encrypted,
        truncated: bundle.truncated,
    })
}

/// 整理单条便签。解析失败不算错误：返回 `result: None` 与原始文本。
#[tauri::command]
pub async fn ai_organize(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<OrganizeReply, String> {
    let (ai, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let key = resolve_key(&state, &ai)?;
        let bundle = {
            let core = state.core.lock().unwrap();
            context::build_context(&core, std::slice::from_ref(&rel_path), ai.allow_encrypted)
        };
        (ai, key, bundle)
    };

    let note = bundle
        .notes
        .first()
        .ok_or_else(|| single_note_error(&bundle))?;
    let messages = prompt::organize_messages(note.title.as_deref(), &note.body);
    let reply = send_chat(&ai, &key, &messages, 0.2, 800).await?;
    let result = prompt::parse_organize(&reply.content);
    Ok(OrganizeReply {
        result,
        raw: reply.content,
    })
}

/// 从单条便签提取待办。解析失败不算错误：`todos` 为空并返回原始文本。
#[tauri::command]
pub async fn ai_extract_todos(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<TodosReply, String> {
    let (ai, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let key = resolve_key(&state, &ai)?;
        let bundle = {
            let core = state.core.lock().unwrap();
            context::build_context(&core, std::slice::from_ref(&rel_path), ai.allow_encrypted)
        };
        (ai, key, bundle)
    };

    let note = bundle
        .notes
        .first()
        .ok_or_else(|| single_note_error(&bundle))?;
    let messages = prompt::todos_messages(note.title.as_deref(), &note.body);
    let reply = send_chat(&ai, &key, &messages, 0.2, 800).await?;
    let todos = prompt::parse_todos(&reply.content).unwrap_or_default();
    Ok(TodosReply {
        todos,
        raw: reply.content,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_vault_ignores_session_key() {
        assert_eq!(key_state_for(true, true, false), "locked");
        assert!(!can_use_session(true));
    }

    #[test]
    fn locked_vault_reports_locked_even_with_stored_key() {
        assert_eq!(key_state_for(false, true, true), "locked");
    }

    #[test]
    fn unlocked_session_reports_session() {
        assert_eq!(key_state_for(true, false, true), "session");
        assert!(can_use_session(false));
    }

    #[test]
    fn unlocked_stored_reports_stored() {
        assert_eq!(key_state_for(false, false, true), "stored");
        assert_eq!(key_state_for(false, false, false), "none");
    }

    #[test]
    fn disabled_ai_is_rejected_by_command_gate() {
        assert_eq!(DISABLED_HINT, "AI 已关闭，请先在设置中启用");
        let mut ai = AiSettings::default();
        assert!(!ai.enabled);
        assert_eq!(require_enabled(&ai).unwrap_err(), DISABLED_HINT);
        ai.enabled = true;
        assert!(require_enabled(&ai).is_ok());
    }
}
