//! 主代理侧的接线：把凭据代理接到拾笺的核心与界面上。
//!
//! 子模块（`protocol` / `requests` / `server`）只管协议与进程内的请求登记，
//! 不知道「密钥在哪儿」「谁来点头」。这里补上那两半：
//!
//! - [`CoreSecretSource`]：别名 → 保险箱里那条加密便签的正文。
//! - [`UiApprovalGate`]：把「允许这一次取用」变成界面上的一次点头。
//!
//! **别名的约定**：一条加密便签带 `agent:<别名>` 这个标签，就是一个别名。
//! 用标签而不是新建一张表，是因为标签本来就是用户给便签起名字的地方，
//! 保险箱里已有的标签体系不需要再发明一套命名空间。
//!
//! **值的取用路径**：别名 → 标签匹配 → 加密便签 → 解密 → 明文。明文只在
//! [`CoreSecretSource::resolve`] 返回的那一瞬间存在，之后由 `Zeroizing`
//! 负责清零；它不进日志、不进协议响应体、不进界面。

use std::sync::Arc;
use std::time::Duration;

use tauri::Manager;
use zeroize::Zeroizing;

use super::protocol::AliasInfo;
use super::server::{ApprovalGate, SecretSource};
use crate::AppState;

/// 标签前缀：带这个前缀的加密便签就是一个可供 Agent 取用的别名。
///
/// 前缀带 `agent:` 是为了不和用户自己的标签混在一起——用户给便签打的
/// 标签是给他们自己看的。
pub const ALIAS_TAG_PREFIX: &str = "agent:";

/// 从便签标签里解析出它声明的别名（没有这个标签就不是别名）。
pub fn alias_of(tags: &[String]) -> Option<String> {
    tags.iter().find_map(|tag| {
        tag.strip_prefix(ALIAS_TAG_PREFIX)
            .map(str::trim)
            .filter(|alias| !alias.is_empty())
            .map(str::to_owned)
    })
}

/// 凭据来源：从保险箱里按别名取密钥。
///
/// 别名找不到时返回的是一句「没有这个别名」，**不含**任何明文——错误消息会
/// 进日志，进日志的东西必须是能公开的。
///
/// 它拿着 `AppHandle` 而不是核心的副本：核心里有索引与解密缓存，副本会
/// 是一份快照——用户刚存进去的密钥，副本里还没有。
pub struct CoreSecretSource {
    app: tauri::AppHandle,
}

impl CoreSecretSource {
    pub fn new(app: tauri::AppHandle) -> CoreSecretSource {
        CoreSecretSource { app }
    }
}

impl SecretSource for CoreSecretSource {
    fn resolve(&self, alias: &str) -> Result<Zeroizing<String>, String> {
        let state = self.app.state::<AppState>();
        let Some((_rel_path, body)) = crate::lock(&state.core).secret_body_for_alias(alias) else {
            return Err(format!("没有这个别名：{alias} / no such alias: {alias}"));
        };
        Ok(body)
    }

    fn list(&self) -> Vec<AliasInfo> {
        let state = self.app.state::<AppState>();
        crate::lock(&state.core).alias_infos()
    }
}

/// 一条等待中的审批：别名与回话的发送端。
///
/// 别名留在等待表里是给审计台账用的：审批 id 只是流水号，「哪条密钥被取用」
/// 才是有用的那半。
type PendingApproval = (String, std::sync::mpsc::Sender<bool>);

/// 等待界面裁决的通道。
type PendingMap = std::sync::Mutex<std::collections::HashMap<String, PendingApproval>>;

/// 人工审批闸门：每次取用密钥都要界面上点一次头。
///
/// 代理是**逐次**审批的：一次点头只管一次取用，下次还要再点。这不是繁琐，
/// 而是因为明文一旦交出去就收不回来了。
///
/// 审批请求通过 Tauri 事件送到界面，界面的裁决经命令回来。这里等的是一个
/// 通道，超时就是拒绝——宁可让调用方失败，也不能在没有人的情况下把密钥给出去。
pub struct UiApprovalGate {
    /// 送出审批请求的回调（发 Tauri 事件）。
    notify: Box<dyn Fn(String, String, String) + Send + Sync>,
    /// 等待界面裁决的通道。值是别名与发送端：别名要留给审计台账。
    pending: Arc<PendingMap>,
    /// 下一次审批请求的序号，用来配对界面回来的裁决。
    seq: Arc<std::sync::atomic::AtomicU64>,
}

impl UiApprovalGate {
    /// 新建闸门。`notify` 收到的是 `(审批 id, 别名, 环境变量名)`。
    pub fn new(notify: impl Fn(String, String, String) + Send + Sync + 'static) -> UiApprovalGate {
        UiApprovalGate {
            notify: Box::new(notify),
            pending: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    /// 界面的裁决回来了：`true` 允许，`false` 拒绝。
    ///
    /// 返回这次审批对应的别名（如果还在等待表里）：审计台账要记「哪条
    /// 密钥被取用了」，审批 id 只是流水号，别名才是有用的那半。
    pub fn decide(&self, approval_id: &str, approved: bool) -> Option<String> {
        let entry = crate::lock(&self.pending).remove(approval_id);
        let (alias, sender) = entry?;
        let _ = sender.send(approved);
        Some(alias)
    }

    /// 有多少条审批在等人点头。
    pub fn pending_count(&self) -> usize {
        crate::lock(&self.pending).len()
    }
}

/// 审批最多等多久。超时的后果是「拒绝」：没人点头的取用就是不允许的。
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

impl ApprovalGate for UiApprovalGate {
    fn approve(&self, alias: &str, env_name: &str) -> Result<(), String> {
        let seq = self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let approval_id = format!("approval-{seq}");
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        crate::lock(&self.pending).insert(approval_id.clone(), (alias.to_owned(), tx));
        (self.notify)(approval_id.clone(), alias.to_owned(), env_name.to_owned());

        let outcome = rx.recv_timeout(APPROVAL_TIMEOUT);
        // 无论结果如何，这条审批都要从等待表里去掉：留着的记录会让计数一直涨。
        crate::lock(&self.pending).remove(&approval_id);
        match outcome {
            Ok(true) => Ok(()),
            Ok(false) => Err("用户拒绝了这次取用 / the user denied this request".into()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                Err("等待人工确认超时 / timed out waiting for the user's approval".into())
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err("审批通道已关闭 / the approval channel is closed".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alias_comes_from_the_agent_tag() {
        assert_eq!(
            alias_of(&["work".into(), "agent:github".into()]),
            Some("github".to_string())
        );
        assert_eq!(alias_of(&["agent: my-key ".into()]), Some("my-key".into()));
        assert_eq!(alias_of(&["work".into()]), None);
        assert_eq!(alias_of(&["agent:".into()]), None);
        assert_eq!(alias_of(&[]), None);
    }
}
