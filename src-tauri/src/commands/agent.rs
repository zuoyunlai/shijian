//! 凭据代理的命令层：开关、状态、审批与待办请求。
//!
//! 代理本身在 [`crate::agent`]；这里只做三件事：
//!
//! - 开启/关闭：启一次就写好端口与令牌文件，停一次就把它们删掉——不留一个
//!   「关了但文件还在」的入口。
//! - 审批：界面上的「允许这一次」回到等待方。
//! - 待办请求：CLI 声明要一条新密钥时，界面上要能看见并录入。

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State};

use super::run_blocking;
use crate::AppState;
use crate::agent::host::{CoreSecretSource, UiApprovalGate};
use crate::agent::{AgentServer, PendingRequests};
use crate::core::NoteRecord;

/// 审批请求送到界面时带的事件名。
pub const APPROVAL_EVENT: &str = "agent-approval-requested";
/// 待处理密钥请求送到界面时带的事件名。
pub const REQUEST_EVENT: &str = "agent-request-declared";

/// Creates or overwrites an Agent credential alias from the card template.
#[tauri::command]
pub async fn create_agent_alias(
    app: AppHandle,
    alias: String,
    secret: String,
) -> Result<NoteRecord, String> {
    run_blocking(app, move |state| {
        crate::lock(&state.core)
            .create_alias_note(&alias, &secret)
            .map_err(|err| format!("{err:#}"))
    })
    .await
}

/// 代理的运行状态（给设置页看）。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    /// 代理是否在跑。
    pub running: bool,
    /// 实际监听的回环端口；没跑时为 0。
    pub port: u16,
    /// 有多少条密钥请求在等人录入。
    pub pending_requests: usize,
    /// 有多少条取用请求在等人点头。
    pub pending_approvals: usize,
}

/// 开启代理。
///
/// 端口由系统分配，令牌是新生成的：两者都写进配置目录，CLI 从那里读。
/// 令牌不随界面显示——它是代理唯一的门。
///
/// 同步命令：整个过程没有 IO 等待（端口由系统当场分配），做成 async 只会
/// 让 `State` 借用跨不过 await。
#[tauri::command]
pub fn agent_start(app: AppHandle, state: State<'_, AppState>) -> Result<AgentStatus, String> {
    let requests = Arc::new(PendingRequests::with_notifier(
        Arc::new({
            let app = app.clone();
            move |alias: &str, value: &str| {
                // 界面录入的密钥要真的落进保险箱：登记成一条加密便签，并给它打上
                // `agent:<别名>` 标签，这样它立刻就是一个可取用的别名。
                let state = app.state::<AppState>();
                crate::lock(&state.core)
                    .store_secret_for_alias(alias, value)
                    .map_err(|err| format!("{err:#}"))
            }
        }),
        {
            let app = app.clone();
            move |id: &str, alias: &str, label: Option<&str>| {
                let _ = app.emit(
                    REQUEST_EVENT,
                    (id.to_owned(), alias.to_owned(), label.map(str::to_owned)),
                );
            }
        },
    ));
    let gate = Arc::new(UiApprovalGate::new({
        let app = app.clone();
        move |approval_id, alias, env_name| {
            let _ = app.emit(APPROVAL_EVENT, (approval_id, alias, env_name));
        }
    }));
    let token = crate::agent::issue_token();
    let server = AgentServer::start(
        token.clone(),
        Arc::new(CoreSecretSource::new(app.clone())),
        gate.clone(),
        requests.clone(),
    )
    .map_err(|err| format!("启动代理失败 / cannot start the agent proxy: {err}"))?;

    let port = server.port();
    // 令牌与端点文件：CLI 靠它们找到代理。两份都写，缺一份 CLI 就连不上。
    write_secret_file(&crate::agent::token_path(), &token)?;
    write_endpoint_file(&crate::agent::endpoint_path(), port, &token)?;

    let mut slot = crate::lock(&state.agent);
    if let Some(mut previous) = slot.take() {
        // 已经在跑：先停旧的，再挂新的，避免两个监听同时存在。
        previous.server.stop();
    }
    *slot = Some(AgentRuntime {
        server,
        gate,
        requests,
    });
    Ok(AgentStatus {
        running: true,
        port,
        pending_requests: 0,
        pending_approvals: 0,
    })
}

/// 关闭代理：停监听、删令牌与端点文件。
///
/// 删文件是必须的：留着令牌文件就等于给下一次的启动留了一把旧钥匙。
#[tauri::command]
pub fn agent_stop(state: State<'_, AppState>) -> Result<AgentStatus, String> {
    let mut slot = crate::lock(&state.agent);
    if let Some(mut runtime) = slot.take() {
        runtime.server.stop();
    }
    drop(slot);
    let _ = std::fs::remove_file(crate::agent::token_path());
    let _ = std::fs::remove_file(crate::agent::endpoint_path());
    Ok(AgentStatus {
        running: false,
        port: 0,
        pending_requests: 0,
        pending_approvals: 0,
    })
}

/// 代理当前的运行状态。
#[tauri::command]
pub fn agent_status(state: State<'_, AppState>) -> AgentStatus {
    let guard = crate::lock(&state.agent);
    match guard.as_ref() {
        Some(runtime) => AgentStatus {
            running: true,
            port: runtime.server.port(),
            pending_requests: runtime.requests.list_pending_with_ids().len(),
            pending_approvals: runtime.gate.pending_count(),
        },
        None => AgentStatus {
            running: false,
            port: 0,
            pending_requests: 0,
            pending_approvals: 0,
        },
    }
}

/// 界面对一次取用请求的裁决。
///
/// `approved` 为真才放行。这里不做别的检查：等待方拿到的就是界面上点的
/// 那一次。
#[tauri::command]
pub fn agent_decide(
    state: State<'_, AppState>,
    approval_id: String,
    approved: bool,
) -> Result<(), String> {
    let guard = crate::lock(&state.agent);
    let Some(runtime) = guard.as_ref() else {
        return Err("代理没有在运行 / the agent proxy is not running".into());
    };
    let alias = runtime.gate.decide(&approval_id, approved);
    // 审计记「哪条密钥被批准/拒绝取用」，不记密钥本身。
    crate::audit::record(
        if approved {
            "agent.approve"
        } else {
            "agent.deny"
        },
        alias.as_deref(),
    );
    Ok(())
}

/// 待处理的密钥录入请求（给界面列出来）。
#[tauri::command]
pub fn agent_pending_requests(state: State<'_, AppState>) -> Vec<(String, String, Option<String>)> {
    let guard = crate::lock(&state.agent);
    let Some(runtime) = guard.as_ref() else {
        return Vec::new();
    };
    runtime
        .requests
        .list_pending_with_ids()
        .into_iter()
        .map(|(id, request)| (id, request.alias, request.label))
        .collect()
}

/// 界面录入了密钥：交给登记表落库并唤醒等待方。
#[tauri::command]
pub fn agent_fulfill_request(
    state: State<'_, AppState>,
    request_id: String,
    value: String,
) -> Result<(), String> {
    let guard = crate::lock(&state.agent);
    let Some(runtime) = guard.as_ref() else {
        return Err("代理没有在运行 / the agent proxy is not running".into());
    };
    runtime.requests.fulfill(&request_id, &value)
}

/// 界面拒绝了这条录入请求。
#[tauri::command]
pub fn agent_reject_request(
    state: State<'_, AppState>,
    request_id: String,
    reason: Option<String>,
) -> Result<(), String> {
    let guard = crate::lock(&state.agent);
    let Some(runtime) = guard.as_ref() else {
        return Err("代理没有在运行 / the agent proxy is not running".into());
    };
    let reason =
        reason.unwrap_or_else(|| "用户拒绝了这次录入 / the user declined this request".to_string());
    runtime.requests.reject(&request_id, &reason)
}

/// 列出所有密钥别名（只含元信息，不含密钥值）。
///
/// 别名就是带 `agent:<别名>` 标签的加密便签；这里不要求代理正在运行——
/// 用户可以先在设置页建好别名，再去打开代理。
#[tauri::command]
pub fn agent_list_aliases(state: State<'_, AppState>) -> Vec<crate::agent::AliasInfo> {
    crate::lock(&state.core).alias_infos()
}

/// 在设置页保存一条密钥别名。
///
/// 值存成加密便签并打上 `agent:<别名>` 标签；同名别名已存在时覆盖原便签
/// 的正文，不再新建一条。保险箱锁定时拒绝。
#[tauri::command]
pub fn agent_add_alias(
    state: State<'_, AppState>,
    alias: String,
    value: String,
) -> Result<(), String> {
    let alias = alias.trim().to_owned();
    if !crate::agent::protocol::is_valid_alias(&alias) {
        return Err(
            "别名不能为空，也不能含空格、/、\\ 或 = / the alias is empty or contains invalid characters"
                .into(),
        );
    }
    if value.is_empty() {
        return Err("密钥不能为空 / the secret is empty".into());
    }
    let value = zeroize::Zeroizing::new(value);
    crate::lock(&state.core)
        .store_secret_for_alias(&alias, value.as_str())
        .map_err(|err| format!("{err:#}"))?;
    // 审计只记「新增/更新了哪个别名」，不记密钥。
    crate::audit::record("agent.alias.add", Some(&alias));
    Ok(())
}

/// 移除一个别名：只去掉便签上的 `agent:<别名>` 标签，便签本身保留。
#[tauri::command]
pub fn agent_remove_alias(state: State<'_, AppState>, alias: String) -> Result<(), String> {
    let removed = crate::lock(&state.core)
        .remove_alias(&alias)
        .map_err(|err| format!("{err:#}"))?;
    if !removed {
        return Err("没有这个别名 / no such alias".into());
    }
    crate::audit::record("agent.alias.remove", Some(&alias));
    Ok(())
}

/// 代理运行时需要挂在应用状态上的东西。
pub struct AgentRuntime {
    /// 监听本身：析构即停，端口跟着进程消失。
    pub server: AgentServer,
    /// 人工审批闸门。
    pub gate: Arc<UiApprovalGate>,
    /// 待录入的密钥请求登记表。
    pub requests: Arc<PendingRequests>,
}

/// 写令牌文件：只给本人读（0600），内容就是令牌本身。
fn write_secret_file(path: &std::path::Path, token: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("创建配置目录失败 / cannot create the config dir: {err}"))?;
    }
    std::fs::write(path, token.as_bytes())
        .map_err(|err| format!("写令牌文件失败 / cannot write the token file: {err}"))?;
    restrict_permissions(path);
    Ok(())
}

/// 写端点文件：CLI 靠它找到端口与令牌。
fn write_endpoint_file(path: &std::path::Path, port: u16, token: &str) -> Result<(), String> {
    let payload = serde_json::json!({ "port": port, "token": token });
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("创建配置目录失败 / cannot create the config dir: {err}"))?;
    }
    std::fs::write(path, payload.to_string().as_bytes())
        .map_err(|err| format!("写端点文件失败 / cannot write the endpoint file: {err}"))?;
    restrict_permissions(path);
    Ok(())
}

/// 把文件权限收到只有本人可读。
///
/// 令牌文件是代理的门：别的用户读到它就能取密钥。Windows 上没有 0600，
/// 用 `icacls` 把继承的权限收掉；失败不致命（文件仍在用户的配置目录里），
/// 但要说一句。
fn restrict_permissions(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            let mut permissions = metadata.permissions();
            permissions.set_mode(0o600);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_default();
        if user.is_empty() {
            return;
        }
        let _ = std::process::Command::new("icacls")
            .arg(path)
            .arg("/inheritance:r")
            .arg("/grant")
            .arg(format!("{user}:F"))
            .output();
    }
}
