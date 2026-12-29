//! Agent 凭据代理：外部 CLI 要某条密钥时，向正在运行的拾笺进程索取。
//!
//! 这条链路的全部意义就是**明文只走一条路**：拾笺把密钥注入子进程的环境
//! 变量，密钥不进 CLI 的 stdout、不进日志、不进模型上下文、不进任何协议
//! 响应体。别的进程想用密钥，就得让人在拾笺里点一次头。
//!
//! 模块分工：
//!
//! - [`protocol`]：跨进程的 JSON 约定（别名、运行请求与响应、密钥请求）。
//! - [`requests`]：进程内的「待人工处理请求」登记表——谁要哪条密钥、等谁点头。
//! - [`server`]：只绑定 127.0.0.1 的回环 HTTP 服务，把上面两块接起来，
//!   并定义 [`SecretSource`] 与 [`ApprovalGate`] 两个由主代理实现的接口。
//!
//! 接线由主代理负责：实现 [`SecretSource`]（从核心取密钥）、实现
//! [`ApprovalGate`]（把审批接到界面上），然后在设置里开启代理并把端口与
//! 令牌写进 [`endpoint_path`]。

pub mod host;
pub mod protocol;
pub mod requests;
pub mod server;

pub use host::{CoreSecretSource, UiApprovalGate};
pub use protocol::{AliasInfo, RequestState, RunRequest, RunResponse, SecretRequest};
pub use requests::{PendingRequests, RequestOutcome};
pub use server::{AgentServer, ApprovalGate, SecretSource};

use std::path::PathBuf;

/// 令牌文件路径：`dirs::config_dir()/suishouji/agent.token`。
///
/// 令牌由主代理在开启代理时写在这里，CLI 读不到它就连不上代理。文件内容
/// 只是令牌本身（外面包一层空白也没关系），不含端口。
pub fn token_path() -> PathBuf {
    config_dir().join("suishouji").join("agent.token")
}

/// 代理端点文件路径：与 [`token_path`] 同目录，内容形如
/// `{"port":12345,"token":"..."}`。
///
/// 主代理写、CLI 读。两份文件分开是为了让「端口」和「令牌」可以各自独立
/// 换新：换端口不必作废令牌，换令牌也不必告诉 CLI 换端口。
pub fn endpoint_path() -> PathBuf {
    config_dir().join("suishouji").join("agent.json")
}

/// 配置目录；拿不到就退回当前目录——总比让调用方处理 Option 强。
fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// 生成 32 字节随机令牌，返回小写 hex 字符串（64 个字符）。
///
/// 系统随机数不可用时宁可崩也不退化成弱随机：这道令牌是代理唯一的门，
/// 弱随机等于没有门。这种情况在正常机器上不会发生，真发生了也说明系统
/// 出问题了，静默给一个可猜的令牌比直接失败危险得多。
pub fn issue_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("系统随机数不可用 / no system randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
