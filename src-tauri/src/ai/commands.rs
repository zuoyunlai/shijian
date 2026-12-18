//! AI 命令：状态、密钥生命周期与连接测试。
//!
//! 异步命令的锁纪律：`std::sync::MutexGuard` 只在同步块内短暂持有，取完
//! `AiSettings` / `AiKey` 等所需数据就释放，绝不跨 `.await`。

use std::collections::HashMap;

use serde::Serialize;
use tauri::State;

use super::client::{self, AiError, ChatMessage, Usage};
use super::config::{self, AiKey, normalize_base_url};
use super::context::{self, ContextBundle};
use super::policy::{self, OutboundPolicy};
use super::prompt::{self, OrganizeResult};
use super::{embedding, rag, semantic, translate};
use crate::AppState;
use crate::core::NoteRecord;
use crate::settings::{AiRoleConfig, AiRoleKind, AiSettings};

const REMEMBER_HINT: &str = "请先设置并解锁保险箱，或选择仅本次会话使用";
const MODEL_HINT: &str = "请先配置 AI 模型";
const USE_CHAT_HINT: &str = "该角色使用通用模型的服务商，请设置通用模型的密钥";
const EMBEDDING_HINT: &str = "未配置语义检索模型";
const SEMANTIC_NOTICE_HINT: &str = "请先确认语义索引的外发提示";
const NOTICE_HINT: &str = "请先确认内容外发提示";
/// 单次 `/embeddings` 请求最多带这么多条正文/分块。
const EMBED_BATCH: usize = 16;
/// 单批嵌入失败后的最多重试次数（含首次）：限流 / 5xx / 超时等瞬时失败重试，
/// 4xx（鉴权、参数）不重试。
const EMBED_MAX_ATTEMPTS: u32 = 3;
/// 退避基数：第 1 次重试等 500ms，第 2 次等 1s（指数退避，有上限）。
const EMBED_BACKOFF_BASE_MS: u64 = 500;
/// RAG 检索先取这么多分块候选，再按便签去重、限额整理成来源。
const RAG_CANDIDATE_CHUNKS: usize = 24;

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
    pub embedding_ready: bool,
    pub fast_ready: bool,
    pub semantic_model: String,
    pub embedding_notice_accepted: bool,
    pub fast_notice_accepted: bool,
    /// Whether the web-search switch can do anything for this provider. The
    /// frontend renders from this instead of re-deriving it from `provider`.
    pub search_supported: bool,
    /// i18n key explaining why it cannot; empty when it can.
    pub search_unsupported_reason: String,
    /// Whether the provider reports how many searches ran; when it does not, the
    /// UI must stay silent instead of claiming nothing was searched.
    pub search_count_supported: bool,
}

/// 「问我的笔记」引用的一条来源便签。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteCitation {
    pub rel_path: String,
    pub title: String,
    /// 来源片段的一行摘要，供界面展示；完整片段只在提示词里。
    pub snippet: String,
}

/// 对话回复，附带上下文组装时的跳过/截断统计。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiReply {
    pub content: String,
    pub usage: Option<Usage>,
    /// 联网时答案引用的来源；未联网时为空。
    pub citations: Vec<client::Citation>,
    /// 本次实际执行的搜索次数。
    pub searches: u32,
    pub skipped_locked: usize,
    pub skipped_encrypted: usize,
    pub truncated: bool,
    /// 联网搜索尝试过但失败（超时、被拒、没结果）。UI 要说出来，
    /// 否则用户会以为答案基于网上的资料。
    pub search_failed: bool,
    /// 本轮随请求发出的图片张数。
    pub images_sent: usize,
    /// 有图片没发出去：模型不支持看图、体积/张数超限或读取失败。
    pub images_skipped: usize,
    /// 图片没发出的原因（i18n key）；为空表示没有需要解释的跳过。
    pub images_skipped_reason: String,
    /// 「问我的笔记」检索到的来源便签；未启用该模式时为空。
    pub note_citations: Vec<NoteCitation>,
    /// RAG 检索方式：`none` / `semantic` / `keyword` / `hybrid`。
    pub rag_mode: String,
    /// 本次进入提示词的来源中是否包含加密便签。前端据此决定 AI 结果存卡片
    /// 时是否沿用加密，避免把加密来源的派生内容写成明文卡片。
    pub used_encrypted: bool,
}

/// 整理回复：解析成功给出结构化结果，失败只返回原始文本。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeReply {
    pub result: Option<OrganizeResult>,
    pub raw: String,
    /// True when the note was longer than `MAX_NOTE_CHARS` and only its first
    /// 6000 characters were analyzed.
    pub truncated: bool,
}

/// 待办回复：解析失败时 `todos` 为空，仍返回原始文本。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodosReply {
    pub todos: Vec<prompt::ExtractedTodo>,
    pub raw: String,
    pub truncated: bool,
}

/// 批量扫描产出的一条待办候选：还没写进任何便签，等用户确认。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoCandidate {
    pub rel_path: String,
    pub title: String,
    pub text: String,
    pub due: Option<String>,
}

/// 一次扫描的结果：候选与「实际发出去的 / 跳过的 / 失败的」条数。
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanTodosReply {
    pub candidates: Vec<TodoCandidate>,
    pub scanned: usize,
    pub skipped: usize,
    pub failed: usize,
    /// Notes longer than 6000 characters that were analyzed only up to the limit.
    pub truncated: usize,
}

/// 捕获判断回复：解析失败时 `kind: None`，仍返回原始文本。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifyReply {
    pub kind: Option<String>,
    pub excerpt: bool,
    pub reason: String,
    pub raw: String,
    pub truncated: bool,
}

/// 采集理解结果：几条要点、标签候选与相似便签。
///
/// 摘要不落库：它是剪存之后立刻给用户的一次性理解，看过就丢；只有标签会
/// 在用户点采纳后写进便签，而且只写便签自己的 `tags`。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureBlurb {
    /// 捕获判断与理解来自同一次模型请求；解析失败时 `kind` 为空。
    pub kind: Option<String>,
    pub excerpt: bool,
    pub reason: String,
    pub summary: Vec<String>,
    pub tags: Vec<String>,
    /// 检索与融合在本地完成；相似便签结果不随聊天请求外发。
    pub similar: Vec<NoteCitation>,
    pub truncated: bool,
}

/// 逐段翻译结果：合并后的新正文、请求时的原文、目标语言与翻译段数。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateReply {
    pub body: String,
    pub source_body: String,
    pub target: String,
    pub translated: usize,
}

/// Settings 界面看到的语义索引状态。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticStatus {
    pub configured: bool,
    pub model_key: String,
    pub indexed: usize,
    pub total: usize,
    /// True when the vector table still holds vectors from a different
    /// embedding model / endpoint: semantic search would silently miss notes
    /// until the index is rebuilt.
    pub stale: bool,
}

/// 一次语义索引/更新运行的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticResult {
    pub indexed: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// 一条语义检索命中：可见便签记录与余弦相似度得分。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticHit {
    pub record: NoteRecord,
    pub score: f32,
}

/// Embedding 连接测试结果：向量维度与模型名。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingTest {
    pub dim: usize,
    pub model: String,
}

fn current_settings(state: &AppState) -> AiSettings {
    crate::lock(&state.settings).ai.clone()
}

/// Whitelist role names coming from the frontend; absent means chat.
fn parse_role(role: Option<String>) -> Result<String, String> {
    match role.as_deref() {
        None | Some("chat") => Ok("chat".into()),
        Some("embedding") => Ok("embedding".into()),
        Some("fast") => Ok("fast".into()),
        Some(other) => Err(format!("未知的 AI 角色：{other}")),
    }
}

fn session_key(state: &AppState, role: &str) -> Option<AiKey> {
    crate::lock(&state.ai_session).get(role).cloned()
}

/// Candidate key roles for a resolved config: the role's own key first, then
/// the chat key (deduped when the role inherits chat).
fn key_roles(cfg: &AiRoleConfig) -> Vec<&'static str> {
    if cfg.key_role == "chat" {
        vec!["chat"]
    } else {
        vec![cfg.key_role, "chat"]
    }
}

/// 配置过保险箱但当前锁定才算“锁定”：从未配置的保险箱不算。
fn vault_locked(state: &AppState) -> bool {
    let core = crate::lock(&state.core);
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

fn key_state(state: &AppState, vault_locked: bool, stored: &HashMap<String, AiKey>) -> String {
    let session = can_use_session(vault_locked) && session_key(state, "chat").is_some();
    let has_stored = !vault_locked && stored.contains_key("chat");
    key_state_for(session, vault_locked, has_stored).into()
}

/// Config-only readiness: enabled and a fully resolved role. Lock state and
/// keys are combined separately in [`status`].
fn role_config_ready(ai: &AiSettings, kind: AiRoleKind) -> bool {
    ai.enabled && ai.role(kind).is_some()
}

/// Whether a usable key exists (session or stored) for `cfg`, or the provider
/// is keyless. Never returns an error, so it is safe for status reporting.
fn role_has_key(state: &AppState, cfg: &AiRoleConfig, stored: &HashMap<String, AiKey>) -> bool {
    let roles = key_roles(cfg);
    {
        let session = crate::lock(&state.ai_session);
        for role in &roles {
            if session
                .get(*role)
                .is_some_and(|key| key.matches(&cfg.provider, &cfg.base_url))
            {
                return true;
            }
        }
    }
    for role in &roles {
        if stored
            .get(*role)
            .is_some_and(|key| key.matches(&cfg.provider, &cfg.base_url))
        {
            return true;
        }
    }
    keyless(&cfg.provider)
}

fn stored_roles(state: &AppState, vault_locked: bool) -> HashMap<String, AiKey> {
    if vault_locked {
        return HashMap::new();
    }
    let root = crate::lock(&state.root).clone();
    let core = crate::lock(&state.core);
    if core.vault.is_unlocked() {
        config::load_roles(&root, &core.vault).unwrap_or_default()
    } else {
        HashMap::new()
    }
}

fn status(state: &AppState) -> AiStatus {
    let ai = current_settings(state);
    let vault_locked = vault_locked(state);
    // One decrypt of ai.json.enc for the whole status read.
    let stored = stored_roles(state, vault_locked);
    let key_state = key_state(state, vault_locked, &stored);
    let chat = ai.role(AiRoleKind::Chat);
    let embedding = ai.role(AiRoleKind::Embedding);
    let fast = ai.role(AiRoleKind::Fast);
    let ready = !vault_locked
        && role_config_ready(&ai, AiRoleKind::Chat)
        && chat
            .as_ref()
            .is_some_and(|cfg| role_has_key(state, cfg, &stored));
    let embedding_ready = !vault_locked
        && role_config_ready(&ai, AiRoleKind::Embedding)
        && embedding
            .as_ref()
            .is_some_and(|cfg| role_has_key(state, cfg, &stored));
    let fast_ready = !vault_locked
        && role_config_ready(&ai, AiRoleKind::Fast)
        && fast
            .as_ref()
            .is_some_and(|cfg| role_has_key(state, cfg, &stored));
    let semantic_model = embedding
        .as_ref()
        .map(|cfg| cfg.model.clone())
        .unwrap_or_default();
    let embedding_notice_accepted = embedding
        .as_ref()
        .is_some_and(|cfg| ai.notice_accepted(&cfg.provider, &cfg.base_url));
    let fast_notice_accepted = fast
        .as_ref()
        .is_some_and(|cfg| ai.notice_accepted(&cfg.provider, &cfg.base_url));
    let support = crate::ai::capability::search_support(&ai.provider, &ai.base_url, &ai.model);
    AiStatus {
        enabled: ai.enabled,
        provider: ai.provider,
        base_url: ai.base_url,
        model: ai.model,
        allow_encrypted: ai.allow_encrypted,
        key_state,
        ready,
        vault_locked,
        embedding_ready,
        fast_ready,
        semantic_model,
        embedding_notice_accepted,
        fast_notice_accepted,
        search_supported: support.native,
        search_unsupported_reason: support.reason.to_string(),
        search_count_supported: support.reports_count,
    }
}

#[tauri::command]
pub fn ai_status(state: State<'_, AppState>) -> AiStatus {
    status(&state)
}

/// Appends `fingerprint` unless it is already present. Returns whether the
/// list changed.
fn record_notice_ack(ai: &mut AiSettings, fingerprint: &str) -> bool {
    if ai.notice_acks.iter().any(|ack| ack == fingerprint) {
        return false;
    }
    ai.notice_acks.push(fingerprint.to_owned());
    true
}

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

/// The non-chat role inherits the chat connection when `use_chat` is on.
fn role_uses_chat(ai: &AiSettings, role: &str) -> bool {
    match role {
        "embedding" => ai.embedding.use_chat,
        "fast" => ai.fast.use_chat,
        _ => false,
    }
}

/// Provider/base URL a role's key is bound to.
fn role_endpoint(ai: &AiSettings, role: &str) -> (String, String) {
    match role {
        "embedding" if !ai.embedding.use_chat => {
            (ai.embedding.provider.clone(), ai.embedding.base_url.clone())
        }
        "fast" if !ai.fast.use_chat => (ai.fast.provider.clone(), ai.fast.base_url.clone()),
        _ => (ai.provider.clone(), ai.base_url.clone()),
    }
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
                    config::clear_stored(&root, &core.vault, &role)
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
            config::save_stored(&root, &core.vault, &role, &ai_key)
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
        config::clear_stored(&root, &core.vault, &role).map_err(|err| match err {
            config::AiKeyError::Locked => "保险箱已锁定".into(),
            other => format!("清除 AI 密钥失败：{other}"),
        })
    })
    .await
}

/// 解析某个角色当前可用的 key：按 [`key_roles`] 顺序先会话后落盘；无需密钥
/// 的服务商允许没有 key。返回的 key 必须仍与角色当前 `provider` + `base_url` 绑定。
fn resolve_role_key(
    state: &AppState,
    ai: &AiSettings,
    kind: AiRoleKind,
) -> Result<Option<AiKey>, String> {
    // 锁定优先：会话密钥在锁定时必须失效，即使清空逻辑尚未执行也不能使用。
    let locked = vault_locked(state);
    if !can_use_session(locked) {
        return Err(AiError::Locked.to_string());
    }

    let cfg = ai.role(kind).ok_or_else(|| MODEL_HINT.to_string())?;
    let roles = key_roles(&cfg);
    let mut mismatched = false;

    {
        let session = crate::lock(&state.ai_session);
        for role in &roles {
            if let Some(key) = session.get(*role) {
                if key.matches(&cfg.provider, &cfg.base_url) {
                    return Ok(Some(key.clone()));
                }
                mismatched = true;
            }
        }
    }

    let root = crate::lock(&state.root).clone();
    let core = crate::lock(&state.core);
    if core.vault.is_unlocked() {
        for role in &roles {
            match config::load_role(&root, &core.vault, role).map_err(|err| err.to_string())? {
                Some(key) if key.matches(&cfg.provider, &cfg.base_url) => {
                    return Ok(Some(key));
                }
                Some(_) => mismatched = true,
                None => {}
            }
        }
    }

    if mismatched {
        return Err(AiError::ProviderMismatch.to_string());
    }
    if keyless(&cfg.provider) {
        return Ok(None);
    }
    Err(AiError::NoKey.to_string())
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

/// 交给搜索接口的查询词长度上限。接口按原样搜索、不会改写，把整段长文丢过去
/// 只会换回一堆无关结果，所以截断后交给它。
const SEARCH_QUERY_CHARS: usize = 200;

/// 取最后一条用户消息作为搜索查询词。
///
/// 带图的消息是内容块数组，正文要从 `text` 块里取；只按字符串读会让联网搜索
/// 在“提问 + 配图”时拿不到查询词。
fn last_user_query(messages: &[client::ChatMessage]) -> Option<String> {
    let text = messages
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .map(|message| message.content.plain_text())?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let total = trimmed.chars().count();
    let mut query: String = trimmed.chars().take(SEARCH_QUERY_CHARS).collect();
    if total > SEARCH_QUERY_CHARS {
        query.push('…');
    }
    Some(query)
}

/// 单条便签没有任何内容进入上下文时，按原因给出可读错误。
fn single_note_error(bundle: &ContextBundle) -> String {
    if bundle.skipped_locked > 0 {
        "保险箱已锁定，无法使用该便签作为上下文".into()
    } else if bundle.skipped_secret > 0 {
        "该便签被标记为密钥，默认不会发往 AI；如需使用，请先取消密钥标记或改为其它分类".into()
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

/// 外发许可的后端闸门。
///
/// 前端已经弹过确认，但同意状态只存在前端的 `notice_acks` 里：任何前端
/// 缺陷或注入脚本都能在一次请求里同时改掉它和设置本身。后端必须自己再查
/// 一次，否则「首次外发需确认」只是一句提示，不是约束。
fn require_notice(ai: &AiSettings, cfg: &AiRoleConfig) -> Result<(), String> {
    if ai.notice_accepted(&cfg.provider, &cfg.base_url) {
        Ok(())
    } else {
        Err(NOTICE_HINT.into())
    }
}

/// 便签外发前的统一检查：锁定、加密、密钥与空正文的规则只有 [`OutboundPolicy`]
/// 一份，捕获判断、分类、采集理解与翻译共用这一道闸。
pub fn note_send_gate(record: &NoteRecord, policy: OutboundPolicy) -> Result<(), String> {
    policy.gate(record)
}

/// 调用聊天接口，`api_key` 为空（如 Ollama）时不带鉴权头。
pub(super) async fn send_chat(
    role: &AiRoleConfig,
    key: &Option<AiKey>,
    messages: &[ChatMessage],
    temperature: f32,
    max_tokens: u32,
) -> Result<client::ChatReply, String> {
    // 非流式（翻译 / 分类 / 摘要）不支持中途取消，传一个永不置位的标志。
    let cancel = std::sync::atomic::AtomicBool::new(false);
    send_chat_with_tools(
        role,
        key,
        messages,
        temperature,
        max_tokens,
        None,
        &[],
        None,
        &cancel,
    )
    .await
}

/// 同上，但可以声明服务端工具（联网搜索 / 读链接）。`stream` 为 `Some` 时走 SSE
/// 流式：每个正文增量推到 channel；失败且尚未推过任何 delta 时降级回一次性，
/// 保证不支持 stream 的端点用户无感知。`cancel` 被前端置位时流式读取立即中止。
#[allow(clippy::too_many_arguments)]
async fn send_chat_with_tools(
    role: &AiRoleConfig,
    key: &Option<AiKey>,
    messages: &[ChatMessage],
    temperature: f32,
    max_tokens: u32,
    tools: Option<&[serde_json::Value]>,
    extra_body: &[(&str, serde_json::Value)],
    stream: Option<&tauri::ipc::Channel<String>>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<client::ChatReply, String> {
    let api_key = key
        .as_ref()
        .map(|key| key.api_key.as_str())
        .filter(|secret| !secret.is_empty());
    let params = client::ChatParams {
        base_url: &role.base_url,
        model: &role.model,
        api_key,
        messages,
        temperature,
        max_tokens,
        tools,
        // 联网时关掉思考，否则会变成“深度搜索”（反复搜索/开页，最多约 20 步）。
        // `thinking` 是 DeepSeek 的开关，智谱不认，所以由工具形状决定而不是由 provider
        // 字符串决定——声明了 DeepSeek 工具才关。
        disable_thinking: tools.is_some_and(|declared| {
            declared
                .iter()
                .any(|tool| tool["type"] == "deepseek_web_search")
        }),
        extra_body,
    };
    // 没有 channel：走原一次性路径，行为与流式引入前完全一致。
    let Some(tx) = stream else {
        return client::chat(params).await.map_err(|err| err.to_string());
    };
    // `cancel` is now a per-request flag created for this call; nothing from a
    // previous request can leak into it.
    // 有 channel：流式推送；失败且尚未推过任何 delta 时降级回一次性。
    // 用 AtomicBool 而非 Cell：闭包要跨 await，Future 必须 Send。
    let emitted = std::sync::atomic::AtomicBool::new(false);
    let on_delta = |text: &str| {
        emitted.store(true, std::sync::atomic::Ordering::SeqCst);
        // 前端取消时 channel 已关闭，send 失败忽略——不影响后端聚合。
        let _ = tx.send(text.to_string());
    };
    match client::chat_stream(params, cancel, on_delta).await {
        Ok(reply) => Ok(reply),
        // Only an empty stream (no content at all, e.g. the endpoint ignored
        // `stream` and returned non-SSE JSON) may fall back to a one-shot
        // request. 401/403/429/5xx/timeout/network errors are returned as-is:
        // silently retrying them doubled billing and hammered rate limits.
        Err(AiError::EmptyStream) if !emitted.load(std::sync::atomic::Ordering::SeqCst) => {
            // The fallback must also honour the user's Stop button.
            tokio::select! {
                result = client::chat(params) => result.map_err(|err| err.to_string()),
                _ = async {
                    while !cancel.load(std::sync::atomic::Ordering::SeqCst) {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                } => Err("已取消 / Cancelled".to_string()),
            }
        }
        Err(err) => Err(err.to_string()),
    }
}

/// 前端点「停止」时调用：置位流式取消标志，`chat_stream` 的 select 轮询会在
/// 数百毫秒内中止读取。单次对话模型（同时间只有一条流），全局标志足够。
#[tauri::command]
pub fn ai_cancel_stream(state: State<'_, AppState>) {
    if let Some(flag) = crate::lock(&state.ai_stream_cancel).as_ref() {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// 一条便签是否允许进入 RAG 检索结果（与普通上下文同一道安全闸门）。
pub(super) fn rag_allowed(record: &NoteRecord, policy: OutboundPolicy) -> bool {
    policy.admits(record)
}

/// 关键词一路最多取这么多条候选：只用来和语义一路融合，不需要全库。
const RAG_KEYWORD_NOTES: usize = 20;

/// 语义一路：把查询向量化后在分块索引里取候选，按便签去重只留最相关的一段。
///
/// embedding 未配置、未确认外发提示、密钥不可用或请求失败都返回空——这不是
/// 错误，调用方会退回关键词一路，保证 Ollama 没开或没建索引时功能仍可用。
async fn semantic_lane(state: &AppState, ai: &AiSettings, query: &str) -> Vec<(String, usize)> {
    let Some(embed_cfg) = ai.role(AiRoleKind::Embedding) else {
        return Vec::new();
    };
    if !ai.notice_accepted(&embed_cfg.provider, &embed_cfg.base_url) {
        return Vec::new();
    }
    let Ok(key) = resolve_role_key(state, ai, AiRoleKind::Embedding) else {
        return Vec::new();
    };
    let input: String = query.chars().take(policy::MAX_NOTE_CHARS).collect();
    let Ok(mut vectors) = embedding::embed(
        &embed_cfg.base_url,
        &embed_cfg.model,
        key_secret(&key),
        &[input],
    )
    .await
    else {
        return Vec::new();
    };
    let Some(query_vector) = vectors.pop().filter(|vector| !vector.is_empty()) else {
        return Vec::new();
    };
    let model_key = semantic::model_key(&embed_cfg.provider, &embed_cfg.base_url, &embed_cfg.model);
    let core = crate::lock(&state.core);
    // 分块命中按相似度排序，同一便签先出现的那段就是最相关的一段。
    let mut seen = std::collections::HashSet::new();
    core.index
        .search_chunks(&model_key, &query_vector, RAG_CANDIDATE_CHUNKS)
        .into_iter()
        .filter(|(rel_path, _, _)| seen.insert(rel_path.clone()))
        .map(|(rel_path, chunk, _)| (rel_path, chunk))
        .collect()
}

/// 返回候选与“其中是否有加密便签”。后者是保存 AI 结果为卡片时的权威依据：
/// 前端列表只加载了首屏便签，无法可靠判断 RAG 命中是否含加密正文。
fn rag_candidates_from_hits(
    core: &crate::core::Core,
    hits: &[rag::FusedHit],
    query: &str,
    policy: OutboundPolicy,
) -> (Vec<rag::RagCandidate>, bool) {
    let mut candidates = Vec::new();
    let mut used_encrypted = false;
    for hit in hits {
        let Ok(record) = core.get(&hit.rel_path) else {
            continue;
        };
        if !rag_allowed(&record, policy) {
            continue;
        }
        used_encrypted |= record.encrypted;
        let chunk = hit
            .chunk
            .unwrap_or_else(|| rag::best_chunk_for_query(&record.body, query));
        candidates.push(rag::RagCandidate {
            rel_path: hit.rel_path.clone(),
            title: record.note.source_title,
            body: record.body,
            chunk,
        });
    }
    (candidates, used_encrypted)
}

/// 为「问我的笔记」检索相关片段：语义与关键词两路都跑，再按名次融合。
///
/// 只走其中一路必然漏检：语义检索会把专有名词、编号、代码这类字面信息冲淡，
/// 关键词检索对同义表达无能为力；而关键词还有一处独有价值——它覆盖语义索引
/// 里的加密便签和尚未建索引的便签。融合后再过安全闸门，返回 `(来源, 模式)`，
/// 模式按实际进入提示的来源给出 `hybrid` / `semantic` / `keyword` / `none`。
async fn retrieve_rag(
    state: &AppState,
    ai: &AiSettings,
    query: Option<&str>,
) -> (Vec<rag::RagSource>, String, bool, bool) {
    let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) else {
        return (Vec::new(), "none".into(), false, false);
    };

    let semantic_hits = semantic_lane(state, ai, query).await;
    let keyword_paths: Vec<String> = {
        let core = crate::lock(&state.core);
        core.search_limited(query, RAG_KEYWORD_NOTES)
            .into_iter()
            .map(|record| record.rel_path)
            .collect()
    };
    let fused = rag::fuse(&semantic_hits, &keyword_paths);
    let (candidates, used_encrypted) = {
        let core = crate::lock(&state.core);
        rag_candidates_from_hits(&core, &fused, query, OutboundPolicy::from_settings(ai))
    };
    let (sources, rag_truncated) = rag::select_sources_meta(candidates);

    // 模式说明的是“提示里实际带了什么”，不是“两路各试了什么”：某一路的
    // 命中被安全闸门或条数上限全部挡掉时，说它参与了会误导用户。
    let mut semantic_used = false;
    let mut keyword_used = false;
    for source in &sources {
        if let Some(hit) = fused.iter().find(|hit| hit.rel_path == source.rel_path) {
            semantic_used |= hit.from_semantic;
            keyword_used |= hit.from_keyword;
        }
    }
    let mode = match (semantic_used, keyword_used) {
        (true, true) => "hybrid",
        (true, false) => "semantic",
        (false, true) => "keyword",
        (false, false) => "none",
    };
    (sources, mode.into(), used_encrypted, rag_truncated)
}

/// 基于选中的便签进行多轮对话。客户端传入的 `system` 消息会被丢弃，统一用
/// 服务端构造的系统提示，防止绕过“只依据便签回答”的约束。
///
/// `rag` 为真时启用「问我的笔记」：按最后一条用户消息在全部便签中检索片段，
/// 以带编号来源的形式拼进系统提示，并把来源候选随回复返回供界面展示。
#[tauri::command]
pub async fn ai_chat(
    state: State<'_, AppState>,
    messages: Vec<ChatMessage>,
    rel_paths: Vec<String>,
    // Let the model go beyond the attached notes (still labelled as such).
    extend: Option<bool>,
    // Declare DeepSeek's server-side web tools for this turn.
    web: Option<bool>,
    // Ask across all notes through retrieval-augmented generation.
    rag: Option<bool>,
    // SSE stream: reply text deltas are pushed here as they arrive; the command
    // still returns the complete AiReply (citations / usage) for authoritative
    // backfill. 端点不支持 stream 时后端自动降级回一次性，前端无需关心。
    channel: tauri::ipc::Channel<String>,
) -> Result<AiReply, String> {
    // 同步块内复制 settings/key 并组装上下文，所有 guard 在此释放后再 await。
    let (ai, cfg, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let bundle = {
            let core = crate::lock(&state.core);
            context::build_context(&core, &rel_paths, OutboundPolicy::from_settings(&ai))
        };
        (ai, cfg, key, bundle)
    };

    if rel_paths.len() == 1 && bundle.notes.is_empty() {
        return Err(single_note_error(&bundle));
    }

    // Kimi 的搜索要在调用聊天接口之前自己完成，所以先把查询词取出来再消费 messages。
    let search_query = last_user_query(&messages);
    // The whole transcript stays on screen; the request only carries the
    // recent part that fits the budget.
    let messages = context::trim_history(messages);
    let rag_active = rag.unwrap_or(false);
    let (rag_sources, rag_mode, rag_used_encrypted, rag_truncated) = if rag_active {
        retrieve_rag(&state, &ai, search_query.as_deref()).await
    } else {
        (Vec::new(), String::new(), false, false)
    };
    let kind = crate::ai::capability::search_kind(&cfg.provider, &cfg.base_url, &cfg.model);
    let want_search = web.unwrap_or(false) && kind != crate::ai::capability::SearchKind::None;

    // 自建搜索（Kimi）：搜到就拼进上下文，搜不到就退回不联网，并把失败告诉用户。
    let mut injected = Vec::new();
    let mut web_citations: Vec<client::Citation> = Vec::new();
    let mut web_searches = 0_u32;
    let mut search_failed = false;
    if want_search && kind == crate::ai::capability::SearchKind::Kimi {
        let api_key = key
            .as_ref()
            .map(|key| key.api_key.as_str())
            .filter(|secret| !secret.is_empty());
        match search_query.as_deref() {
            Some(query) => match crate::ai::kimi::search(&cfg.base_url, api_key, query).await {
                Ok(hits) if !hits.is_empty() => {
                    injected.push(ChatMessage::text(
                        "user",
                        crate::ai::kimi::context_message(&hits),
                    ));
                    web_citations = hits
                        .iter()
                        .map(|hit| client::Citation {
                            url: hit.url.clone(),
                            title: Some(hit.title.clone()),
                        })
                        .collect();
                    web_searches = 1;
                }
                _ => search_failed = true,
            },
            None => search_failed = true,
        }
    }

    let mut request = Vec::with_capacity(messages.len() + 2);
    if rag_active {
        request.extend(rag::system_message(&rag_sources, extend.unwrap_or(false)));
    } else {
        request.extend(context::system_message(&bundle, extend.unwrap_or(false)));
    }
    request.extend(injected);
    request.extend(
        messages
            .into_iter()
            .filter(|message| message.role != "system"),
    );

    // 图片挂在最后一条 user 消息上。模型看不懂图时整批降级为纯文本：发过去
    // 只会换回一个 400，而用户什么也读不懂。
    let vision = crate::ai::capability::vision_support(&cfg.provider, &cfg.base_url, &cfg.model);
    let mut images_sent = 0usize;
    let mut images_skipped = bundle.skipped_images;
    let mut images_skipped_reason = bundle.image_skip_reason.clone();
    if !bundle.images.is_empty() {
        if vision.supported {
            let urls: Vec<String> = bundle
                .images
                .iter()
                .map(|data_url| vision.url_style.wrap(data_url))
                .collect();
            images_sent = context::attach_images(&mut request, &urls);
            // 没有 user 消息可挂：这些图与体积超限一样属于“有图未发送”。
            if images_sent == 0 {
                images_skipped += urls.len();
                images_skipped_reason = context::IMAGE_UNREADABLE.to_string();
            }
        } else {
            images_skipped += bundle.images.len();
            if images_skipped_reason.is_empty() {
                images_skipped_reason = vision.reason.to_string();
            }
        }
    }

    // 只有实现了适配器的服务商才认服务端工具；别家会直接 400，所以按能力表
    // 判断而不是看设置。
    let declaration = if want_search {
        crate::ai::capability::declaration_for(kind)
    } else {
        crate::ai::capability::Declaration::default()
    };
    let tools = declaration.tools;
    // Kimi 走预检索，聊天请求里不带 tools，所以按 tools 是否为空决定要不要发。
    let send_tools = (!tools.is_empty()).then_some(tools.as_slice());
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    *crate::lock(&state.ai_stream_cancel) = Some(cancel.clone());
    let reply = send_chat_with_tools(
        &cfg,
        &key,
        &request,
        0.5,
        1024,
        send_tools,
        &declaration.body,
        Some(&channel),
        cancel.as_ref(),
    )
    .await;
    // Clear only our own registration: a newer stream keeps its own flag.
    {
        let mut slot = crate::lock(&state.ai_stream_cancel);
        if slot
            .as_ref()
            .is_some_and(|current| std::sync::Arc::ptr_eq(current, &cancel))
        {
            *slot = None;
        }
    }
    let reply = reply?;
    // 自己搜来的来源优先；服务商自己报的（DeepSeek）在没有时才用。
    let citations = if reply.citations.is_empty() {
        web_citations
    } else {
        reply.citations
    };
    let note_citations = rag_sources
        .iter()
        .map(|source| NoteCitation {
            rel_path: source.rel_path.clone(),
            title: source.title.clone(),
            snippet: source.snippet.clone(),
        })
        .collect();
    Ok(AiReply {
        content: reply.content,
        usage: reply.usage,
        citations,
        searches: reply.searches.max(web_searches),
        skipped_locked: bundle.skipped_locked,
        skipped_encrypted: bundle.skipped_encrypted + bundle.skipped_secret,
        truncated: bundle.truncated || rag_truncated,
        search_failed,
        images_sent,
        images_skipped,
        images_skipped_reason,
        note_citations,
        rag_mode,
        used_encrypted: rag_used_encrypted,
    })
}

/// 整理单条便签。解析失败不算错误：返回 `result: None` 与原始文本。
#[tauri::command]
pub async fn ai_organize(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<OrganizeReply, String> {
    let (cfg, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let bundle = {
            let core = crate::lock(&state.core);
            context::build_context(
                &core,
                std::slice::from_ref(&rel_path),
                OutboundPolicy::from_settings(&ai),
            )
        };
        (cfg, key, bundle)
    };

    let truncated = bundle.truncated;
    let note = bundle
        .notes
        .first()
        .ok_or_else(|| single_note_error(&bundle))?;
    let messages = prompt::organize_messages(note.title.as_deref(), &note.body);
    let reply = send_chat(&cfg, &key, &messages, 0.2, 800).await?;
    let result = prompt::parse_organize(&reply.content);
    Ok(OrganizeReply {
        result,
        raw: reply.content,
        truncated,
    })
}

/// 从单条便签提取待办。解析失败不算错误：`todos` 为空并返回原始文本。
#[tauri::command]
pub async fn ai_extract_todos(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<TodosReply, String> {
    let (cfg, key, bundle) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let bundle = {
            let core = crate::lock(&state.core);
            context::build_context(
                &core,
                std::slice::from_ref(&rel_path),
                OutboundPolicy::from_settings(&ai),
            )
        };
        (cfg, key, bundle)
    };

    let truncated = bundle.truncated;
    let note = bundle
        .notes
        .first()
        .ok_or_else(|| single_note_error(&bundle))?;
    let messages = prompt::todos_messages(note.title.as_deref(), &note.body);
    let reply = send_chat(&cfg, &key, &messages, 0.2, 800).await?;
    let todos = prompt::parse_todos(&reply.content).unwrap_or_default();
    Ok(TodosReply {
        todos,
        raw: reply.content,
        truncated,
    })
}

/// 正文至少这么长才值得为它发一次请求。
const SCAN_MIN_CHARS: usize = 20;
/// 便签里已经有这么多条未完成任务就跳过：作者自己会拆，不必 AI 再补。
const SCAN_MAX_OPEN_TASKS: usize = 5;

/// 扫描最近更新的便签，抽出「写着要做、但没有写成任务行」的隐含待办。
///
/// 只产出候选，不写库：哪一条真的要做，由用户在候选列表里点「接受」。
/// 挑目标、限流与失败计数都交给 [`super::scan`] 的统一通路。
#[tauri::command]
pub async fn ai_scan_todos(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<ScanTodosReply, String> {
    let (cfg, key, policy) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        (cfg, key, OutboundPolicy::from_settings(&ai))
    };
    let outcome = super::scan::run(
        &state,
        &cfg,
        &key,
        policy,
        super::scan::ScanTask {
            limit: limit
                .unwrap_or(super::scan::SCAN_DEFAULT)
                .clamp(1, super::scan::SCAN_MAX),
            // 密钥便签本来就不外发，巡检它们没有意义。
            include_secret: false,
            worth: worth_scanning,
            prompt: prompt::todos_messages,
            parse: prompt::parse_todos,
            // 便签里已经写着同一件事的，不必再建议一次。
            keep: todo_not_already_written,
            temperature: 0.2,
            max_tokens: 800,
        },
    )
    .await;

    Ok(ScanTodosReply {
        candidates: outcome
            .candidates
            .into_iter()
            .map(|hit| TodoCandidate {
                rel_path: hit.rel_path,
                title: hit.title,
                text: hit.item.text,
                due: hit.item.due,
            })
            .collect(),
        scanned: outcome.scanned,
        skipped: outcome.skipped,
        failed: outcome.failed,
        truncated: outcome.truncated,
    })
}

/// 便签正文里还没有这条任务（比对时忽略行尾 `@date`）。
fn todo_not_already_written(body: &str, todo: &prompt::ExtractedTodo) -> bool {
    !task_texts(body).contains(&normalize_task(&todo.text))
}

/// 正文够长、且已有未完成任务不多，才值得为它发一次请求。
fn worth_scanning(body: &str) -> bool {
    body.chars().count() >= SCAN_MIN_CHARS && open_task_count(body) < SCAN_MAX_OPEN_TASKS
}

fn open_task_count(body: &str) -> usize {
    body.lines()
        .filter(|line| is_task_line(line.trim_start()).is_some_and(|(checked, _)| !checked))
        .count()
}

/// 把一行任务行拆成「是否已勾选 + 文本」；不是任务行返回 `None`。
fn is_task_line(line: &str) -> Option<(bool, &str)> {
    let rest = ["- ", "* ", "+ "]
        .iter()
        .find_map(|bullet| line.strip_prefix(bullet))?;
    let rest = rest.strip_prefix('[')?;
    let mut chars = rest.chars();
    let checked = match chars.next()? {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let rest = chars.as_str().strip_prefix(']')?;
    Some((checked, rest))
}

/// 便签里已有的任务文本（已去掉行尾 `@date`），用于避免重复建议。
fn task_texts(body: &str) -> std::collections::HashSet<String> {
    body.lines()
        .filter_map(|line| is_task_line(line.trim_start()))
        .map(|(_, text)| normalize_task(text))
        .collect()
}

/// 去掉行尾的 `@YYYY-MM-DD`，只比文本本身。
fn normalize_task(text: &str) -> String {
    let text = text.trim();
    match text.rsplit_once(" @") {
        Some((head, tail)) if is_date_like(tail.trim()) => head.trim().to_string(),
        _ => text.to_string(),
    }
}

fn is_date_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes
        .iter()
        .enumerate()
        .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    // 形状对但月份/日期不可能（如 2026-13-01）不是真的截止日期，别当它去重。
    let month: u32 = text[5..7].parse().unwrap_or(0);
    let day: u32 = text[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// 判断一条便签应当建议哪些标记（密钥 / 摘录）。只读取服务端加载的正文，
/// 不接受前端直传文本；锁定与未允许的加密便签由 [`note_send_gate`] 拦截，
/// 不会发出任何请求。解析失败不算错误：返回 `kind: None` 与原始文本。
#[tauri::command]
pub async fn ai_classify(
    state: State<'_, AppState>,
    rel_path: String,
) -> Result<ClassifyReply, String> {
    // 同步块内取齐配置/密钥/正文并释放锁，之后才 await。
    let (cfg, key, messages, truncated) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Fast)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Fast)?;
        let record = {
            let core = crate::lock(&state.core);
            core.get(&rel_path).map_err(|err| err.to_string())?
        };
        note_send_gate(&record, OutboundPolicy::from_settings(&ai))?;
        let truncated = policy::over_limit(&record.body);
        let body = policy::truncate_for_prompt(&record.body);
        let messages = prompt::classify_messages(
            record.note.source_title.as_deref(),
            record.note.source_url.as_deref(),
            &body,
        );
        (cfg, key, messages, truncated)
    };

    let reply = send_chat(&cfg, &key, &messages, 0.1, 200).await?;
    Ok(match prompt::parse_classify(&reply.content) {
        Some(result) => ClassifyReply {
            kind: Some(result.kind),
            excerpt: result.excerpt,
            reason: result.reason,
            raw: reply.content,
            truncated,
        },
        None => ClassifyReply {
            kind: None,
            excerpt: false,
            reason: String::new(),
            raw: reply.content,
            truncated,
        },
    })
}

/// 相似便签最多给几条。
const BLURB_SIMILAR: usize = 3;
/// 检索相似便签的词最多这么多字：索引里的长句只能整句短语匹配，几乎必然落空。
const BLURB_QUERY_CHARS: usize = 40;

/// 采集即理解：剪藏保存后立刻读一遍，一次请求给出捕获判断、要点与标签候选。
///
/// 用快速角色：这是“便宜、快、可失败”的活，前端沿用同一道外发闸门（未确认
/// 服务商就不发）。摘要只回给面板，不写进便签——用户没点采纳之前，任何 AI
/// 产出都不落库。相似便签走语义与关键词混合检索，仍只在本地读取库内正文。
#[tauri::command]
pub async fn ai_capture_blurb(
    state: State<'_, AppState>,
    rel_path: String,
    known_tags: Vec<String>,
) -> Result<CaptureBlurb, String> {
    let (ai, cfg, key, messages, query, truncated) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Fast)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Fast)?;
        let record = {
            let core = crate::lock(&state.core);
            core.get(&rel_path).map_err(|err| err.to_string())?
        };
        note_send_gate(&record, OutboundPolicy::from_settings(&ai))?;
        let truncated = policy::over_limit(&record.body);
        let body = policy::truncate_for_prompt(&record.body);
        let messages = prompt::capture_messages(
            record.note.source_title.as_deref(),
            record.note.source_url.as_deref(),
            &body,
            &known_tags,
        );
        let query = similar_query(&record);
        (ai, cfg, key, messages, query, truncated)
    };

    let fused = if query.trim().is_empty() {
        Vec::new()
    } else {
        let semantic_hits = semantic_lane(&state, &ai, &query).await;
        let keyword_paths: Vec<String> = {
            let core = crate::lock(&state.core);
            core.search_limited(&query, RAG_KEYWORD_NOTES)
                .into_iter()
                .map(|record| record.rel_path)
                .collect()
        };
        rag::fuse(&semantic_hits, &keyword_paths)
    };
    let similar = {
        let core = crate::lock(&state.core);
        similar_citations(
            &rel_path,
            &fused,
            &query,
            OutboundPolicy::from_settings(&ai),
            |path| core.get(path).ok(),
        )
    };

    let reply = send_chat(&cfg, &key, &messages, 0.1, 700).await?;
    let result = prompt::parse_capture(&reply.content).unwrap_or_default();
    Ok(CaptureBlurb {
        kind: result.kind,
        excerpt: result.excerpt,
        reason: result.reason,
        summary: result.summary,
        tags: result.tags,
        similar,
        truncated,
    })
}

/// 相似检索用的词：标题优先，没有标题就用正文第一行。
fn similar_query(record: &NoteRecord) -> String {
    let raw = record
        .note
        .source_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            record
                .body
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
        })
        .unwrap_or("");
    raw.chars().take(BLURB_QUERY_CHARS).collect()
}

/// 将融合后的命中整理成相似便签：排除自身、锁定与密钥便签，再取前几条。
///
/// 摘要取实际命中的分块，而不是正文开头：长便签里相关段落往往在后面。
/// 语义命中带回了分块序号；只有关键词命中时按查询词挑最相关的一块。
/// 通过加载闭包读取记录，让排序、过滤与限额可以不依赖真实文件做单元测试。
fn similar_citations(
    rel_path: &str,
    hits: &[rag::FusedHit],
    query: &str,
    policy: OutboundPolicy,
    mut get: impl FnMut(&str) -> Option<NoteRecord>,
) -> Vec<NoteCitation> {
    let mut citations = Vec::new();
    for hit in hits {
        if hit.rel_path == rel_path {
            continue;
        }
        let Some(record) = get(&hit.rel_path) else {
            continue;
        };
        // 密钥便签不该因为“相似”被摆进 AI 面板；锁定与未允许的加密便签同理。
        // 判定统一交给 [`OutboundPolicy`]，不再在这里手抄一遍规则。
        if !policy.admits(&record) {
            continue;
        }
        let chunk = hit
            .chunk
            .unwrap_or_else(|| rag::best_chunk_for_query(&record.body, query));
        let snippet = semantic::chunk_text(&record.body)
            .get(chunk)
            .map(|text| rag::snippet_of(text))
            .unwrap_or_else(|| rag::snippet_of(&record.body));
        citations.push(NoteCitation {
            title: super::display_title(record.note.source_title.as_deref()).to_string(),
            snippet,
            rel_path: record.rel_path,
        });
        if citations.len() == BLURB_SIMILAR {
            break;
        }
    }
    citations
}

/// 逐段双语翻译：删除旧译文块后按段发送给聊天模型，回复必须与原段数一致，
/// 再合并为带 `> 译文：…` 引用块的新正文返回。锁定与未允许的加密便签由
/// [`note_send_gate`] 拦截，不会发出任何请求。前端负责首次外发提示确认。
#[tauri::command]
pub async fn ai_translate(
    state: State<'_, AppState>,
    rel_path: String,
    target: Option<String>,
) -> Result<TranslateReply, String> {
    // 同步块内取齐配置/密钥/正文并释放锁，之后才 await。
    let (cfg, key, source_body, target, segments, inputs) = {
        let ai = current_settings(&state);
        require_enabled(&ai)?;
        let cfg = ai
            .role(AiRoleKind::Chat)
            .ok_or_else(|| MODEL_HINT.to_string())?;
        require_notice(&ai, &cfg)?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Chat)?;
        let record = {
            let core = crate::lock(&state.core);
            core.get(&rel_path).map_err(|err| err.to_string())?
        };
        note_send_gate(&record, OutboundPolicy::from_settings(&ai))?;

        let source_body = record.body.clone();
        // 旧译文先删掉：重新翻译是替换而不是叠加。
        let stripped = translate::strip_translations(&source_body);
        if stripped.trim().is_empty() {
            return Err("便签内容为空".into());
        }
        if policy::over_limit(&stripped) {
            return Err("便签过长（超过 6000 字符），暂时无法整体翻译".into());
        }

        let target = match target.as_deref() {
            None => translate::detect_target(&stripped).to_string(),
            Some("zh") => "zh".to_string(),
            Some("en") => "en".to_string(),
            Some(_) => return Err("翻译目标无效".into()),
        };

        let segments = translate::split_segments(&stripped);
        let inputs = translate::translatable(&segments);
        if inputs.is_empty() {
            return Err("没有可翻译的正文".into());
        }
        (cfg, key, source_body, target, segments, inputs)
    };

    let messages = translate::translate_messages(&target, &inputs);
    // max_tokens 按输入规模动态估算：译文长度与输入相当，长文本固定 4000 会截断
    // 译文丢字；短文本给个下限，整体封顶避免请求过大。约 2 token/字符留余量。
    let input_chars: usize = inputs.iter().map(|s| s.chars().count()).sum();
    let max_tokens: u32 = ((input_chars.saturating_mul(2) + 256) as u32).clamp(256, 8000);
    let reply = send_chat(&cfg, &key, &messages, 0.2, max_tokens).await?;
    let translations = translate::parse_translations(&reply.content, inputs.len())
        .ok_or_else(|| "翻译结果段落数不一致，请重试".to_string())?;
    let body = translate::merge_translations(&segments, &translations)
        .map_err(|_| "翻译结果段落数不一致，请重试".to_string())?;

    Ok(TranslateReply {
        body,
        source_body,
        target,
        translated: inputs.len(),
    })
}

/// 密钥可用于请求的明文形式：空串（无鉴权服务商）等同没有。
fn key_secret(key: &Option<AiKey>) -> Option<&str> {
    key.as_ref()
        .map(|key| key.api_key.as_str())
        .filter(|secret| !secret.is_empty())
}

/// 语义索引命令共用的同步前置检查：启用、embedding 角色、外发确认与密钥。
/// 返回的配置/密钥都是拥有的值，调用方可以安全地跨 `.await`。
fn embedding_setup(state: &AppState) -> Result<(AiRoleConfig, Option<AiKey>, String), String> {
    let ai = current_settings(state);
    require_enabled(&ai)?;
    let cfg = ai
        .role(AiRoleKind::Embedding)
        .ok_or_else(|| EMBEDDING_HINT.to_string())?;
    if !ai.notice_accepted(&cfg.provider, &cfg.base_url) {
        return Err(SEMANTIC_NOTICE_HINT.into());
    }
    let key = resolve_role_key(state, &ai, AiRoleKind::Embedding)?;
    let model_key = semantic::model_key(&cfg.provider, &cfg.base_url, &cfg.model);
    Ok((cfg, key, model_key))
}

/// The embedding model key the settings currently point at (None when no
/// embedding role is configured). Used to abort a write phase whose run was
/// started under a different model/endpoint.
fn current_embedding_key(state: &AppState) -> Option<String> {
    current_settings(state)
        .role(AiRoleKind::Embedding)
        .map(|cfg| semantic::model_key(&cfg.provider, &cfg.base_url, &cfg.model))
}

/// 语义索引状态：`configured` 只看 embedding 角色是否配好；`indexed` 是当前
/// 模型已有的向量数，`total` 是可索引（明文、非空正文）便签数。
#[tauri::command]
pub fn semantic_status(state: State<'_, AppState>) -> SemanticStatus {
    let ai = current_settings(&state);
    let cfg = ai.role(AiRoleKind::Embedding);
    let model_key = cfg
        .as_ref()
        .map(|cfg| semantic::model_key(&cfg.provider, &cfg.base_url, &cfg.model))
        .unwrap_or_default();
    let core = crate::lock(&state.core);
    let indexed = if model_key.is_empty() {
        0
    } else {
        core.index.vector_count(&model_key)
    };
    let stale = cfg.is_some()
        && core
            .index
            .vector_models()
            .iter()
            .any(|model| model != &model_key);
    SemanticStatus {
        configured: cfg.is_some(),
        model_key,
        indexed,
        total: core.index.count_indexable(),
        stale,
    }
}

/// 把所有便签的分块放在同一批请求里嵌入（每批最多 16 块），再按便签归组。
/// 任何一块所在的批次失败，它所属的便签整条记为失败——不把新旧块混写。
/// 返回的 `Vec` 与 `candidates` 一一对应：`Some` 是完整分块向量，`None` 是失败。
async fn embed_candidates(
    cfg: &AiRoleConfig,
    api_key: Option<&str>,
    candidates: &[semantic::ChunkCandidate],
) -> (Vec<Option<Vec<Vec<f32>>>>, Option<String>) {
    let mut per_note: Vec<Vec<Vec<f32>>> = vec![Vec::new(); candidates.len()];
    let mut failed = vec![false; candidates.len()];
    // Borrow chunks from `candidates`; only the current batch of at most
    // EMBED_BATCH strings is cloned for the request body.
    let total_chunks: usize = candidates
        .iter()
        .map(|candidate| candidate.chunks.len())
        .sum();
    let mut flat: Vec<(usize, &str)> = Vec::with_capacity(total_chunks);
    for (note_index, candidate) in candidates.iter().enumerate() {
        for chunk in &candidate.chunks {
            flat.push((note_index, chunk.as_str()));
        }
    }
    let mut first_error: Option<String> = None;
    for batch in flat.chunks(EMBED_BATCH) {
        let inputs: Vec<String> = batch.iter().map(|(_, text)| (*text).to_owned()).collect();
        // 瞬时失败（429/5xx/超时/网络）按指数退避重试；维度不一致与 4xx 直接失败。
        let mut attempt = 0u32;
        let mut last_err: Option<String> = None;
        let outcome: Option<Vec<Vec<f32>>> = loop {
            attempt += 1;
            match embedding::embed(&cfg.base_url, &cfg.model, api_key, &inputs).await {
                Ok(vectors) if semantic::validate_batch(&vectors, batch.len()) => {
                    break Some(vectors);
                }
                Ok(_) => {
                    last_err = None;
                    break None;
                }
                Err(err) => {
                    let retryable = err.is_retryable();
                    last_err = Some(err.to_string());
                    if !retryable || attempt >= EMBED_MAX_ATTEMPTS {
                        break None;
                    }
                    let shift = (attempt - 1).min(8);
                    let backoff = EMBED_BACKOFF_BASE_MS.saturating_mul(1u64 << shift);
                    tokio::time::sleep(std::time::Duration::from_millis(backoff)).await;
                }
            }
        };
        match outcome {
            Some(vectors) => {
                for ((note_index, _), vector) in batch.iter().zip(vectors) {
                    if !failed[*note_index] {
                        per_note[*note_index].push(vector);
                    }
                }
            }
            None => {
                if let Some(msg) = last_err {
                    first_error.get_or_insert(msg);
                } else {
                    first_error.get_or_insert_with(|| "模型返回的向量数量或维度不一致".into());
                }
                for (note_index, _) in batch {
                    failed[*note_index] = true;
                }
            }
        }
    }
    let results = per_note
        .into_iter()
        .enumerate()
        .map(|(note_index, vectors)| {
            if failed[note_index] || vectors.len() != candidates[note_index].chunks.len() {
                None
            } else {
                Some(vectors)
            }
        })
        .collect();
    (results, first_error)
}

/// 重建当前 embedding 模型的全部向量。所有便签的分块按每批最多 16 块合并
/// 嵌入；一条便签的任何一块失败都整条计为失败，但**保留其旧向量**——瞬时失败
/// （限流/超时/5xx）不该把好数据删掉，下次成功重建会覆盖。
///
/// 索引任务按 `rel_path` 串行（见 [`semantic::lock_paths`]），且每条便签在写入
/// 前都会复核正文指纹；嵌入期间被改过的便签这一轮跳过、保留旧向量，等下一次
/// 按新正文重建，不会把旧正文的向量挂到新正文上。
#[tauri::command]
pub async fn semantic_reindex(state: State<'_, AppState>) -> Result<SemanticResult, String> {
    let (cfg, key, model_key, candidates, all) = {
        let (cfg, key, model_key) = embedding_setup(&state)?;
        let core = crate::lock(&state.core);
        let candidates = semantic::indexable(&core);
        // `all` counts every indexed note so `skipped` covers encrypted and
        // empty-body notes the candidate filter dropped. A SQL COUNT avoids
        // loading every note body just to read its length.
        let all = core.index.count_notes();
        (cfg, key, model_key, candidates, all)
    };

    // 整个「快照 → 嵌入 → 校验 → 写入」期间独占这些便签：并发的自动更新不能
    // 在中间插进来写同一批向量。
    let paths: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.rel_path.clone())
        .collect();
    let _serial = semantic::lock_paths(&paths).await;

    let api_key = key_secret(&key);
    let updated = crate::core::time::now_rfc3339();
    let (results, first_error) = embed_candidates(&cfg, api_key, &candidates).await;
    // Vector writes from two generations must not interleave: an old-config
    // run finishing late could otherwise overwrite newer-model vectors for the
    // same paths. The lock is held only for the local DB write phase.
    let _write_serial = semantic::lock_writes().await;
    let mut indexed = 0usize;
    let mut failed = 0usize;
    let mut stale = 0usize;
    {
        let core = crate::lock(&state.core);
        // Re-check under the Core lock: `save_settings` commits a new embedding
        // config only after it can take the Core lock, so if the in-memory
        // config is already different, this run's results belong to a model
        // namespace that is no longer current.
        if current_embedding_key(&state).as_deref() != Some(model_key.as_str()) {
            return Err(
                "嵌入配置已变更，本轮索引结果已丢弃；请按新配置重建索引 / Embedding configuration changed; results discarded, rebuild the index"
                    .into(),
            );
        }
        for (candidate, result) in candidates.iter().zip(results) {
            match result {
                Some(vectors) if semantic::still_current(&core, candidate) => {
                    match core.index.try_put_vectors(
                        &candidate.rel_path,
                        &model_key,
                        &vectors,
                        &updated,
                    ) {
                        Ok(()) => indexed += 1,
                        Err(err) => {
                            eprintln!("向量写入失败 {}: {err}", candidate.rel_path);
                            failed += 1;
                        }
                    }
                }
                Some(_) => {
                    // 正文在嵌入期间被改过：写下去就是旧正文的向量，这一条留到
                    // 下一轮按新正文重建，旧向量原样保留。
                    stale += 1;
                }
                None => {
                    // 嵌入失败（已重试）：保留该便签原有的向量，等下次成功重建覆盖。
                    // 只有「便签不再可索引」（加密/删除/空正文）才在 prune_vectors 里清掉。
                    failed += 1;
                }
            }
        }
        // A note may have been encrypted or deleted while we waited on the
        // network; the notes table already reflects that, so drop any vector the
        // batch writes just resurrected. Also covers a mid-run `switch_root`,
        // whose notes table no longer holds the old root's paths. 只检查本轮
        // 候选路径，避免全表 NOT IN 删除与无谓的 ANN 缓存失效。
        core.index.prune_vectors_for(&paths);
        // 切换模型时旧模型的向量只有在**这一轮全部写成功**后才清理：之前放在
        // 嵌入前清理，一旦本轮失败就只剩半套向量；先建好新的命名空间、确认没有
        // 失败与滞留条目，再收掉旧空间。
        // Only clean the old namespace when every write succeeded; the config
        // check above already guaranteed this run matches the current model.
        if failed == 0
            && stale == 0
            && let Err(err) = core.index.try_prune_vectors_except(&model_key)
        {
            eprintln!("旧模型向量清理失败: {err}");
        }
    }

    if indexed == 0 && failed > 0 {
        return Err(first_error.unwrap_or_else(|| "语义索引失败".into()));
    }
    Ok(SemanticResult {
        indexed,
        skipped: all.saturating_sub(candidates.len()) + stale,
        failed,
    })
}

/// 更新指定便签的向量。读取用 `store.load`（不解密）：读取失败、加密或空正文
/// 的便签删除旧向量并计入 `skipped`；分块嵌入失败时**保留**该条旧向量（瞬时
/// 失败不该清掉好数据），下次成功更新会覆盖。
///
/// 同一便签的更新按 `rel_path` 串行，并在写入前复核正文指纹：嵌入期间正文被
/// 改过的这一条不计入 `indexed`，保留旧向量等下一轮重建。
#[tauri::command]
pub async fn semantic_update(
    state: State<'_, AppState>,
    rel_paths: Vec<String>,
) -> Result<SemanticResult, String> {
    let _serial = semantic::lock_paths(&rel_paths).await;
    let (cfg, key, model_key, prepared, mut skipped) = {
        let (cfg, key, model_key) = embedding_setup(&state)?;
        let core = crate::lock(&state.core);
        let mut prepared: Vec<semantic::ChunkCandidate> = Vec::new();
        let mut skipped = 0usize;
        for rel in &rel_paths {
            let Ok(note) = core.store.load(rel) else {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            };
            if note.encrypted || note.body.trim().is_empty() {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            }
            if policy::is_secret(
                note.secret,
                crate::core::effective_category(&note),
                &note.body,
            ) {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            }
            let chunks = semantic::chunk_text(&note.body);
            if chunks.is_empty() {
                core.index.remove_vector(rel);
                skipped += 1;
                continue;
            }
            prepared.push(semantic::ChunkCandidate {
                rel_path: rel.clone(),
                content_hash: crate::dedup::content_hash(&note.body),
                chunks,
            });
        }
        (cfg, key, model_key, prepared, skipped)
    };

    let api_key = key_secret(&key);
    let updated = crate::core::time::now_rfc3339();
    let (results, _) = embed_candidates(&cfg, api_key, &prepared).await;
    let _write_serial = semantic::lock_writes().await;
    let mut indexed = 0usize;
    let mut failed = 0usize;
    {
        let core = crate::lock(&state.core);
        if current_embedding_key(&state).as_deref() != Some(model_key.as_str()) {
            return Err(
                "嵌入配置已变更，本轮更新结果已丢弃 / Embedding configuration changed; update discarded"
                    .into(),
            );
        }
        for (candidate, result) in prepared.iter().zip(results) {
            match result {
                Some(vectors) if semantic::still_current(&core, candidate) => {
                    match core.index.try_put_vectors(
                        &candidate.rel_path,
                        &model_key,
                        &vectors,
                        &updated,
                    ) {
                        Ok(()) => indexed += 1,
                        Err(err) => {
                            eprintln!("向量写入失败 {}: {err}", candidate.rel_path);
                            failed += 1;
                        }
                    }
                }
                Some(_) => {
                    // 正文在嵌入期间变了：保留旧向量，等下一次按新正文更新。
                    skipped += 1;
                }
                None => {
                    // 嵌入失败（已重试）：保留该便签原有的向量，等下次成功更新覆盖。
                    // 「不再可索引」（加密/删除/空正文/私密）已在上面的准备阶段 remove_vector。
                    failed += 1;
                }
            }
        }
        // Same post-run guard as `semantic_reindex`: encryption/deletion or a root
        // switch during the network calls must not leave a resurrected vector.
        // 只清理这批请求涉及的路径，不再每次保存都全表扫描向量。
        core.index.prune_vectors_for(&rel_paths);
    }

    Ok(SemanticResult {
        indexed,
        skipped,
        failed,
    })
}

/// 语义搜索：嵌入查询后按余弦相似度取前 `limit` 条可见便签。AI 未启用、
/// 未配置、未确认外发提示、锁定或密钥不可用时返回错误，前端静默退化为
/// 关键词搜索。查询正文按 [`policy::MAX_NOTE_CHARS`] 截断。
#[tauri::command]
pub async fn semantic_search(
    state: State<'_, AppState>,
    query: String,
    limit: usize,
) -> Result<Vec<SemanticHit>, String> {
    // 同步前置检查与拥有的值：guard 不跨 await。
    let (cfg, key, model_key) = embedding_setup(&state)?;

    let input: String = query.chars().take(policy::MAX_NOTE_CHARS).collect();
    let embedded = embedding::embed(&cfg.base_url, &cfg.model, key_secret(&key), &[input])
        .await
        .map_err(|err| err.to_string())?;
    let query_vector = embedded
        .into_iter()
        .next()
        .ok_or_else(|| "嵌入模型没有返回向量".to_string())?;

    let core = crate::lock(&state.core);
    // A model/endpoint switch leaves old vectors under another namespace. Do
    // not silently pretend the library has no semantic matches: say the index
    // needs a rebuild, and let the status UI show the same `stale` flag.
    if core.index.vector_count(&model_key) == 0 && !core.index.vector_models().is_empty() {
        return Err(
            "嵌入模型已变更，语义索引需要重建 / Embedding model changed; rebuild the semantic index"
                .into(),
        );
    }
    let hits = core.index.search_vectors(&model_key, &query_vector, limit);
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let mut ranked = Vec::new();
    for (rel, score) in hits {
        // 错误（已删除/读取失败）与锁定、加密便签都不进入结果。
        let Ok(record) = core.get(&rel) else {
            continue;
        };
        if semantic::hit_visible(&record) {
            ranked.push(SemanticHit { record, score });
        }
    }
    Ok(ranked)
}

/// 用 embedding 角色嵌入一条 “ping”，返回向量维度与模型名。与 `ai_test` 一样
/// 属于配置步骤：不要求 AI 已启用，但仍要求保险箱未锁定且密钥可解析。
#[tauri::command]
pub async fn ai_test_embedding(state: State<'_, AppState>) -> Result<EmbeddingTest, String> {
    let (cfg, key) = {
        let ai = current_settings(&state);
        let cfg = ai
            .role(AiRoleKind::Embedding)
            .ok_or_else(|| EMBEDDING_HINT.to_string())?;
        let key = resolve_role_key(&state, &ai, AiRoleKind::Embedding)?;
        (cfg, key)
    };

    let inputs = vec!["ping".to_string()];
    let vectors = embedding::embed(&cfg.base_url, &cfg.model, key_secret(&key), &inputs)
        .await
        .map_err(|err| err.to_string())?;
    Ok(EmbeddingTest {
        dim: vectors.first().map_or(0, Vec::len),
        model: cfg.model,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 采集理解相似检索的测试便签：只关心标题与正文，其余字段保持默认。
    fn blurb_record(title: Option<&str>, body: &str) -> NoteRecord {
        NoteRecord {
            rel_path: "notes/a.md".into(),
            note: crate::note::Note {
                source_title: title.map(str::to_string),
                ..Default::default()
            },
            body: body.into(),
            category: "note".into(),
            encrypted: false,
            locked: false,
            body_hash: None,
        }
    }

    #[test]
    fn similar_query_prefers_the_source_title() {
        let record = blurb_record(Some("季度报表口径"), "正文第一行\n第二行");
        assert_eq!(similar_query(&record), "季度报表口径");
    }

    #[test]
    fn similar_query_falls_back_to_the_first_body_line() {
        // 空白标题等同没有标题；正文里的空行也要跳过。
        let record = blurb_record(Some("   "), "\n\n  第一条有效内容  \n第二行");
        assert_eq!(similar_query(&record), "第一条有效内容");
        assert!(similar_query(&blurb_record(None, "\n  \n")).is_empty());
    }

    #[test]
    fn similar_query_is_capped() {
        // 长句在索引里只能整句短语匹配，所以查询必须截短。
        let long = "长".repeat(BLURB_QUERY_CHARS * 3);
        let record = blurb_record(Some(&long), "正文");
        assert_eq!(similar_query(&record).chars().count(), BLURB_QUERY_CHARS);
    }

    #[test]
    fn similar_citations_fuse_filter_and_cap_in_order() {
        let semantic = vec![
            ("notes/semantic.md".to_string(), 0),
            ("notes/a.md".to_string(), 0),
            ("notes/locked.md".to_string(), 0),
            ("notes/secret.md".to_string(), 0),
        ];
        let keyword = vec![
            "notes/keyword.md".to_string(),
            "notes/semantic.md".to_string(),
            "notes/extra-1.md".to_string(),
            "notes/extra-2.md".to_string(),
        ];
        let hits = rag::fuse(&semantic, &keyword);
        let mut records = Vec::new();
        for path in [
            "notes/semantic.md",
            "notes/keyword.md",
            "notes/locked.md",
            "notes/secret.md",
            "notes/extra-1.md",
            "notes/extra-2.md",
        ] {
            let mut record = blurb_record(Some(path), "相关正文");
            record.rel_path = path.into();
            record.locked = path == "notes/locked.md";
            record.category = if path == "notes/secret.md" {
                "secret".into()
            } else {
                "note".into()
            };
            records.push(record);
        }

        let citations = similar_citations(
            "notes/a.md",
            &hits,
            "",
            OutboundPolicy::new(false),
            |path| {
                records
                    .iter()
                    .find(|record| record.rel_path == path)
                    .cloned()
            },
        );
        let paths: Vec<&str> = citations
            .iter()
            .map(|citation| citation.rel_path.as_str())
            .collect();
        // 双路命中的 semantic 排最前；自身、锁定与密钥不占位，第四名被限额截掉。
        assert_eq!(
            paths,
            vec!["notes/semantic.md", "notes/keyword.md", "notes/extra-1.md"]
        );
    }

    #[test]
    fn similar_citations_snippet_comes_from_the_hit_chunk() {
        // 第一块 600 字开头，换行后是命中段落：第二块从 500 字处起，摘要里能看到关键词。
        let body = format!(
            "{}\n命中段落关键词{}",
            "开头".repeat(300),
            "结尾".repeat(100)
        );
        let mut record = blurb_record(None, &body);
        record.rel_path = "notes/long.md".into();
        // 语义一路命中的是第二块。
        let semantic_hits = vec![("notes/long.md".to_string(), 1)];
        let hits = rag::fuse(&semantic_hits, &[]);
        let citations =
            similar_citations("notes/a.md", &hits, "", OutboundPolicy::new(false), |_| {
                Some(record.clone())
            });
        assert_eq!(citations.len(), 1);
        assert!(
            citations[0].snippet.contains("命中段落关键词"),
            "摘要应取命中的分块而不是正文开头：{}",
            citations[0].snippet
        );

        // 只有关键词命中（没有分块序号）时，按查询词挑最相关的一块。
        let keyword_hits = rag::fuse(&[], &["notes/long.md".to_string()]);
        let citations = similar_citations(
            "notes/a.md",
            &keyword_hits,
            "命中段落关键词",
            OutboundPolicy::new(false),
            |_| Some(record.clone()),
        );
        assert!(citations[0].snippet.contains("命中段落关键词"));
    }

    #[test]
    fn similar_citations_respect_allow_encrypted() {
        // 加密便签未上锁（locked=false）且 is_blocked_secret 对它恒为 false：
        // allow_encrypted=false 时也必须被过滤，与 RAG 的 rag_allowed 一致。
        let mut record = blurb_record(Some("加密便签"), "加密正文");
        record.rel_path = "notes/encrypted.md".into();
        record.encrypted = true;
        let hits = rag::fuse(&[("notes/encrypted.md".to_string(), 0)], &[]);

        let blocked =
            similar_citations("notes/a.md", &hits, "", OutboundPolicy::new(false), |_| {
                Some(record.clone())
            });
        assert!(blocked.is_empty(), "未允许时加密便签不应出现在相似便签");

        let allowed = similar_citations("notes/a.md", &hits, "", OutboundPolicy::new(true), |_| {
            Some(record.clone())
        });
        assert_eq!(allowed.len(), 1, "用户允许后加密便签可参与相似便签");
    }

    #[test]
    fn task_texts_ignore_dates_and_done_state() {
        let body = "- [ ] 交季度报表 @2026-12-20\n- [x] 回复邮件\n正文里的 - [ ] 不算";
        let texts = task_texts(body);
        assert!(texts.contains("交季度报表"));
        assert!(texts.contains("回复邮件"));
        assert_eq!(texts.len(), 2);
    }

    #[test]
    fn normalize_task_strips_a_trailing_date_only() {
        assert_eq!(normalize_task("交报表 @2026-12-20"), "交报表");
        assert_eq!(normalize_task("别再提 @ 我"), "别再提 @ 我");
        assert_eq!(normalize_task("问 @ 谁 @2026-13-01"), "问 @ 谁 @2026-13-01");
    }

    #[test]
    fn worth_scanning_skips_short_bodies_and_task_heavy_notes() {
        assert!(!worth_scanning("太短了"));
        assert!(worth_scanning(
            "周五前把季度报表交给财务，并同步给销售团队。"
        ));
        let heavy = (0..SCAN_MAX_OPEN_TASKS)
            .map(|index| format!("- [ ] 任务{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!worth_scanning(&heavy));
        // 已勾选的不算「未完成」，不该把便签判成任务过多。
        let done = (0..SCAN_MAX_OPEN_TASKS)
            .map(|index| format!("- [x] 任务{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(worth_scanning(&done));
    }

    #[test]
    fn open_task_count_reads_task_lines_only() {
        let body = "- [ ] 甲\n  * [x] 乙\n+ [ ] 丙\n普通一行 - [ ] 不算";
        assert_eq!(open_task_count(body), 2);
    }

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

    #[test]
    fn role_ready_requires_an_effective_model() {
        let mut ai = AiSettings {
            enabled: true,
            provider: "ollama".into(),
            base_url: "http://localhost:11434/v1".into(),
            model: "llama3.1".into(),
            ..Default::default()
        };
        assert!(role_config_ready(&ai, AiRoleKind::Chat));
        assert!(!role_config_ready(&ai, AiRoleKind::Embedding)); // 没配 embedding 模型
        assert!(role_config_ready(&ai, AiRoleKind::Fast)); // 回退 chat 模型
        ai.embedding.model = "nomic-embed-text".into();
        assert!(role_config_ready(&ai, AiRoleKind::Embedding));
    }

    #[test]
    fn role_key_names_are_whitelisted() {
        assert_eq!(
            parse_role(Some("embedding".to_string())),
            Ok("embedding".to_string())
        );
        assert_eq!(parse_role(None), Ok("chat".to_string()));
        assert!(parse_role(Some("image".to_string())).is_err());
    }

    #[test]
    fn note_send_gate_rejects_locked_and_disallowed_encrypted_notes() {
        let rec = |locked: bool, encrypted: bool, body: &str| NoteRecord {
            rel_path: "notes/x.md".into(),
            note: crate::note::Note::default(),
            body: body.into(),
            category: "note".into(),
            encrypted,
            locked,
            body_hash: None,
        };
        assert!(note_send_gate(&rec(true, true, ""), OutboundPolicy::new(true)).is_err());
        assert!(note_send_gate(&rec(false, true, "secret"), OutboundPolicy::new(false)).is_err());
        assert!(note_send_gate(&rec(false, true, "secret"), OutboundPolicy::new(true)).is_ok());
        assert!(note_send_gate(&rec(false, false, "  "), OutboundPolicy::new(false)).is_err());
        assert!(note_send_gate(&rec(false, false, "plain"), OutboundPolicy::new(false)).is_ok());
    }

    #[test]
    fn note_send_gate_rejects_unencrypted_secrets() {
        let rec = |secret: bool, category: &str| NoteRecord {
            rel_path: "notes/x.md".into(),
            note: crate::note::Note {
                secret,
                ..Default::default()
            },
            body: "ghp_abcdefghijklmnopqrstuvwx1234567890".into(),
            category: category.into(),
            encrypted: false,
            locked: false,
            body_hash: None,
        };
        assert!(note_send_gate(&rec(true, "note"), OutboundPolicy::new(true)).is_err());
        assert!(note_send_gate(&rec(false, "secret"), OutboundPolicy::new(true)).is_err());
        // A category override to "note" must not turn the content gate off.
        assert!(note_send_gate(&rec(false, "note"), OutboundPolicy::new(false)).is_err());

        let plain = NoteRecord {
            rel_path: "notes/plain.md".into(),
            note: crate::note::Note::default(),
            body: "an ordinary note".into(),
            category: "note".into(),
            encrypted: false,
            locked: false,
            body_hash: None,
        };
        assert!(note_send_gate(&plain, OutboundPolicy::new(false)).is_ok());
    }

    #[test]
    fn the_search_query_reads_text_blocks_of_an_image_turn() {
        // A turn with an image is a block array; the query must still be found,
        // otherwise web search silently gets no query whenever the user attaches
        // a picture.
        let mut message = ChatMessage::text("user", "上海明天天气");
        message
            .content
            .push_images(&["data:image/png;base64,QUJD".into()]);
        assert_eq!(last_user_query(&[message]).as_deref(), Some("上海明天天气"));
        assert_eq!(
            last_user_query(&[ChatMessage::text("assistant", "x")]),
            None
        );
    }

    #[test]
    fn recording_a_notice_ack_is_idempotent_and_endpoint_scoped() {
        let mut ai = AiSettings::default();
        let deepseek =
            crate::settings::notice_fingerprint("deepseek", "https://api.deepseek.com/v1/");
        assert!(record_notice_ack(&mut ai, &deepseek));
        assert!(!record_notice_ack(&mut ai, &deepseek), "already recorded");
        assert!(ai.notice_accepted("deepseek", "https://api.deepseek.com/v1"));
        assert!(!ai.notice_accepted("openai", "https://api.openai.com/v1"));
    }

    #[test]
    fn the_backend_refuses_to_send_before_the_notice_is_accepted() {
        let mut ai = AiSettings {
            enabled: true,
            provider: "deepseek".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            ..Default::default()
        };
        let cfg = ai.role(AiRoleKind::Chat).unwrap();
        // Nothing accepted yet: the backend refuses even if the frontend
        // forgets to ask.
        assert!(require_notice(&ai, &cfg).is_err());
        ai.notice_acks.push(crate::settings::notice_fingerprint(
            &cfg.provider,
            &cfg.base_url,
        ));
        assert!(require_notice(&ai, &cfg).is_ok());
        // A different endpoint is a different destination: the old consent
        // does not carry over.
        let other = AiRoleConfig {
            provider: "deepseek".into(),
            base_url: "https://api.deepseek.com/v2".into(),
            model: "deepseek-chat".into(),
            key_role: "chat",
        };
        assert!(require_notice(&ai, &other).is_err());
    }

    #[test]
    fn rag_gate_matches_the_send_rules() {
        let rec = |locked: bool, encrypted: bool, secret: bool, body: &str| NoteRecord {
            rel_path: "notes/x.md".into(),
            note: crate::note::Note {
                secret,
                ..Default::default()
            },
            body: body.into(),
            category: "note".into(),
            encrypted,
            locked,
            body_hash: None,
        };
        assert!(rag_allowed(
            &rec(false, false, false, "quarterly report"),
            OutboundPolicy::new(false)
        ));
        // Locked, secret and (unless allowed) encrypted notes stay out of RAG.
        assert!(!rag_allowed(
            &rec(true, true, false, "quarterly"),
            OutboundPolicy::new(true)
        ));
        assert!(!rag_allowed(
            &rec(false, false, true, "quarterly"),
            OutboundPolicy::new(true)
        ));
        assert!(!rag_allowed(
            &rec(false, true, false, "quarterly"),
            OutboundPolicy::new(false)
        ));
        assert!(rag_allowed(
            &rec(false, true, false, "quarterly"),
            OutboundPolicy::new(true)
        ));
        // A token-looking body is a secret even when filed as a note.
        assert!(!rag_allowed(
            &rec(
                false,
                false,
                false,
                "ghp_abcdefghijklmnopqrstuvwx1234567890"
            ),
            OutboundPolicy::new(true)
        ));
    }

    /// 契约测试：加密 / 密钥 / 锁定 / 空正文四维组合下，命令层的每一道闸门
    /// 都必须给出与 [`OutboundPolicy`] 相同的结论。新增 AI 入口若绕过策略模块，
    /// 这条测试就是它的护栏。
    #[test]
    fn every_outbound_gate_agrees_with_the_policy() {
        let rec = |locked: bool, encrypted: bool, secret: bool, body: &str| NoteRecord {
            rel_path: "notes/x.md".into(),
            note: crate::note::Note {
                secret,
                ..Default::default()
            },
            body: body.into(),
            category: if secret {
                "secret".into()
            } else {
                "note".into()
            },
            encrypted,
            locked,
            body_hash: None,
        };
        let cases = [
            rec(true, false, false, "季度报表"),
            rec(true, true, false, "季度报表"),
            rec(false, true, false, "季度报表"),
            rec(false, true, true, "季度报表"),
            rec(false, false, true, "季度报表"),
            rec(
                false,
                false,
                false,
                "ghp_abcdefghijklmnopqrstuvwx1234567890",
            ),
            rec(false, false, false, "  "),
            rec(false, false, false, "季度报表"),
        ];
        for allow_encrypted in [false, true] {
            let policy = OutboundPolicy::new(allow_encrypted);
            for record in &cases {
                let word = format!("{record:?} allow={allow_encrypted}");
                assert_eq!(
                    note_send_gate(record, policy).is_ok(),
                    policy.admits(record),
                    "命令闸门与策略不一致：{word}"
                );
                assert_eq!(
                    rag_allowed(record, policy),
                    policy.admits(record),
                    "RAG 闸门与策略不一致：{word}"
                );
                let hits = rag::fuse(&[(record.rel_path.clone(), 0)], &[]);
                let citations =
                    similar_citations("notes/other.md", &hits, "季度报表", policy, |_| {
                        Some(record.clone())
                    });
                assert_eq!(
                    citations.len(),
                    usize::from(policy.admits(record)),
                    "相似便签闸门与策略不一致：{word}"
                );
            }
        }
    }

    #[test]
    fn rag_keyword_candidates_skip_secrets_and_blank_notes() {
        let dir = tempfile::tempdir().unwrap();
        let mut core =
            crate::core::Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
        let plain = core
            .create(Some("季度报表的结论在这里".into()), None)
            .unwrap();
        core.create(Some("   ".into()), None).unwrap();
        // A token note must never enter the RAG candidate list.
        core.create(Some("ghp_abcdefghijklmnopqrstuvwx1234567890".into()), None)
            .unwrap();
        let paths: Vec<String> = core
            .search_limited("季度报表", RAG_KEYWORD_NOTES)
            .into_iter()
            .map(|record| record.rel_path)
            .collect();
        let (candidates, used_encrypted) = rag_candidates_from_hits(
            &core,
            &rag::fuse(&[], &paths),
            "季度报表",
            OutboundPolicy::new(false),
        );
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].rel_path, plain.rel_path);
        assert_eq!(candidates[0].chunk, 0);
        assert!(!used_encrypted);
    }

    #[test]
    fn rag_chunk_candidates_keep_the_hit_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let mut core =
            crate::core::Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
        let long: String = (0..200).map(|i| format!("段落{i}。\n")).collect();
        let rec = core.create(Some(long), None).unwrap();
        let hits = rag::fuse(
            &[(rec.rel_path.clone(), 1)],
            &["notes/missing.md".to_string()],
        );
        let (candidates, _) =
            rag_candidates_from_hits(&core, &hits, "段落", OutboundPolicy::new(false));
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].chunk, 1);
    }
}
