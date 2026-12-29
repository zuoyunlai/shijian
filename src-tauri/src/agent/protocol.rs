//! 跨进程的 JSON 约定：CLI 与拾笺之间说的话。
//!
//! 字段名一律 camelCase（手写解析的 CLI 也读得懂），并且**只有元信息能过
//! 协议**：别名列表带的是别名、笔记 id、更新时间与标签，绝不带值——值只走
//! 子进程的环境变量这一条路。
//!
//! 校验（环境变量名、别名）也放在这里：它们决定明文最终会落到什么位置，
//! 属于协议的一部分，不该散在各个处理器里各写一遍。

use serde::{Deserialize, Serialize};

/// 一个别名的元信息（不含密钥值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasInfo {
    /// 用户给密钥起的名字。
    pub alias: String,
    /// 承载这条密钥的笔记 id（保险箱里那一条）。
    pub note_id: String,
    /// 最后更新时间。
    pub updated: String,
    /// 标签，仅供人辨认。
    pub tags: Vec<String>,
}

/// 一次「用某条密钥跑某条命令」的请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    /// 用哪条密钥。
    pub alias: String,
    /// 密钥注入哪个环境变量。
    pub env_name: String,
    /// 要执行的命令：`command[0]` 是程序，其余是参数。
    pub command: Vec<String>,
    /// 工作目录；缺省时用拾笺自己的当前目录。
    #[serde(default)]
    pub cwd: Option<String>,
    /// 超时秒数；缺省表示不限时。
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
}

/// 子进程的运行结果。
///
/// 只回退出码与输出：明文不在这里，因为明文从来就没进过这条链路。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResponse {
    /// 退出码；被信号杀掉或超时时为 `None`。
    pub exit_code: Option<i32>,
    /// 是否因为超时被终止。
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

/// 「我需要一条新密钥」的声明。
///
/// 这是**声明**而不是投递：用户先告诉拾笺「我要 key 名叫 X」，之后在界面上
/// 把它填进去。值从界面来，不从 CLI 来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretRequest {
    pub alias: String,
    /// 给人看的说明（哪台机器、哪种用途）。
    #[serde(default)]
    pub label: Option<String>,
}

/// 请求的四种状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestState {
    /// 还在等人处理。
    Pending,
    /// 人已经填好了。
    Fulfilled,
    /// 人明确拒绝了。
    Rejected,
    /// 没人管它，过期了。
    Expired,
}

impl RequestState {
    /// 协议里用的名字（小写）。
    pub fn as_str(self) -> &'static str {
        match self {
            RequestState::Pending => "pending",
            RequestState::Fulfilled => "fulfilled",
            RequestState::Rejected => "rejected",
            RequestState::Expired => "expired",
        }
    }
}

/// 环境变量名是否合法：只允许 POSIX 风格的 `[A-Za-z_][A-Za-z0-9_]*`。
///
/// 这个名字会直接进子进程的环境表，所以规矩要严：名字非法时
/// `Command::env` 会 panic，而含空格、`=` 或非 ASCII 的名字子进程自己都
/// 读不懂。与其等子进程莫名其妙地失败，不如在入口就挡下来。
pub fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|char| char.is_ascii_alphanumeric() || char == '_')
}

/// 别名是否合法。
///
/// 别名会出现在界面、日志，甚至可能被拼进文件名，所以：不能为空、不能有
/// 空白或控制字符、不能带路径分隔符（免得被当成路径用）、不能带 `=`
/// （免得被写进环境变量赋值）。
pub fn is_valid_alias(alias: &str) -> bool {
    if alias.trim().is_empty() || alias.len() > 128 {
        return false;
    }
    !alias
        .chars()
        .any(|char| char.is_whitespace() || char.is_control() || matches!(char, '/' | '\\' | '='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names_follow_the_posix_shape() {
        for name in ["API_KEY", "_PRIVATE", "a1", "A_B_9"] {
            assert!(is_valid_env_name(name), "{name} should be allowed");
        }
        // 空、含空格、含 =、含非 ASCII、含路径分隔符、数字开头都要挡掉。
        for name in [
            "",
            " ",
            "API KEY",
            "API_KEY=1",
            "密钥",
            "KEYé",
            "a/b",
            "a\\b",
            "a.b",
            "1KEY",
            "KEY-1",
        ] {
            assert!(!is_valid_env_name(name), "{name} should be rejected");
        }
    }

    #[test]
    fn aliases_reject_whitespace_and_path_separators() {
        // 「github」是合法的别名（它同时出现在下面的允许表里），所以这里只列
        // 真正非法的形态。
        for alias in ["my key", "a/b", "a\\b", "a=b", "  ", ""] {
            assert!(!is_valid_alias(alias), "{alias} should be rejected");
        }
        for alias in ["github", "内网密码", "key-1", "key_2"] {
            assert!(is_valid_alias(alias), "{alias} should be allowed");
        }
    }

    #[test]
    fn the_protocol_types_serialize_with_camel_case_names() {
        let request = RunRequest {
            alias: "github".into(),
            env_name: "GITHUB_TOKEN".into(),
            command: vec!["gh".into(), "auth".into()],
            cwd: Some("/tmp".into()),
            timeout_seconds: Some(30),
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["alias"], "github");
        assert_eq!(json["envName"], "GITHUB_TOKEN");
        assert_eq!(json["command"][1], "auth");
        assert_eq!(json["cwd"], "/tmp");
        assert_eq!(json["timeoutSeconds"], 30);

        let response = RunResponse {
            exit_code: Some(3),
            timed_out: false,
            stdout: "out".into(),
            stderr: String::new(),
        };
        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(json["exitCode"], 3);
        assert_eq!(json["timedOut"], false);
        assert_eq!(json["stdout"], "out");

        let info = AliasInfo {
            alias: "github".into(),
            note_id: "n1".into(),
            updated: "2026-01-01".into(),
            tags: vec!["work".into()],
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["noteId"], "n1");
        assert_eq!(json["tags"][0], "work");

        let secret = SecretRequest {
            alias: "github".into(),
            label: Some("工作机".into()),
        };
        let json = serde_json::to_value(&secret).unwrap();
        assert_eq!(json["alias"], "github");
        assert_eq!(json["label"], "工作机");
    }

    #[test]
    fn request_states_serialize_in_lower_case() {
        for (state, name) in [
            (RequestState::Pending, "pending"),
            (RequestState::Fulfilled, "fulfilled"),
            (RequestState::Rejected, "rejected"),
            (RequestState::Expired, "expired"),
        ] {
            assert_eq!(
                serde_json::to_value(state).unwrap(),
                serde_json::json!(name)
            );
            assert_eq!(state.as_str(), name);
        }
    }

    #[test]
    fn a_run_request_accepts_a_missing_cwd_and_timeout() {
        let request: RunRequest =
            serde_json::from_str(r#"{"alias":"x","envName":"K","command":["echo"]}"#).unwrap();
        assert_eq!(request.cwd, None);
        assert_eq!(request.timeout_seconds, None);
        assert_eq!(request.command, vec!["echo".to_string()]);
    }
}
