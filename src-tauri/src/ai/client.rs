//! OpenAI 兼容的 `/chat/completions` 客户端：请求构造、回复解析与 HTTP 调用。

use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::config::normalize_base_url;

/// 单条对话消息，字段名与 OpenAI 兼容接口一致。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// 令牌用量；服务商不返回 `usage` 时整体为 `None`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub prompt_tokens: Option<u32>,
    pub completion_tokens: Option<u32>,
}

/// 一次聊天补全的回复。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatReply {
    pub content: String,
    pub usage: Option<Usage>,
}

/// `NotConfigured` / `Disabled` 属于命令层的错误契约，聊天命令在后续任务中
/// 才会构造它们；先保持接口完整，避免死代码告警。
#[allow(dead_code)]
#[derive(Debug, Error)]
pub enum AiError {
    #[error("未配置 AI")]
    NotConfigured,
    #[error("AI 已关闭")]
    Disabled,
    #[error("保险箱已锁定")]
    Locked,
    #[error("缺少 API key")]
    NoKey,
    #[error("服务商或接口地址已变更，请重新输入 API key")]
    ProviderMismatch,
    #[error("请求失败（{0}）：{1}")]
    Http(u16, String),
    #[error("请求超时")]
    Timeout,
    #[error("返回格式无效：{0}")]
    Parse(String),
    #[error("读写失败：{0}")]
    Io(String),
}

/// 与设计一致：单次请求 60 秒超时。
const TIMEOUT_SECS: u64 = 60;
/// 错误正文只保留开头这么多字符，避免把整页 HTML 塞进提示。
const ERROR_BODY_CHARS: usize = 300;
const INVALID_REPLY: &str = "模型返回格式无效";

/// `{base}/chat/completions`；`base` 忽略首尾空白与结尾 `/`。
pub fn endpoint(base_url: &str) -> String {
    format!("{}/chat/completions", normalize_base_url(base_url))
}

/// OpenAI 兼容的请求体。
pub fn build_request(
    model: &str,
    messages: &[ChatMessage],
    temperature: f32,
    max_tokens: u32,
) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "messages": messages,
        "temperature": temperature_number(temperature),
        "max_tokens": max_tokens,
    })
}

/// `f32 as f64` 会把 0.2 扩宽成 0.20000000298023224；按 f32 的最短十进制
/// 形式转成 JSON 数字，请求体里仍是 0.2，与其他 OpenAI 客户端一致。
fn temperature_number(temperature: f32) -> serde_json::Value {
    temperature
        .to_string()
        .parse::<f64>()
        .ok()
        .and_then(serde_json::Number::from_f64)
        .map(serde_json::Value::Number)
        .unwrap_or(serde_json::Value::Null)
}

/// 从回复 JSON 中取 `choices[0].message.content` 与可选 `usage`。
pub fn parse_reply(body: &str) -> Result<ChatReply, AiError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|_| AiError::Parse(INVALID_REPLY.into()))?;
    let content = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AiError::Parse(INVALID_REPLY.into()))?;
    let usage = value.get("usage").and_then(|usage| {
        let prompt_tokens = usage
            .get("prompt_tokens")
            .and_then(|tokens| tokens.as_u64())
            .map(|tokens| tokens as u32);
        let completion_tokens = usage
            .get("completion_tokens")
            .and_then(|tokens| tokens.as_u64())
            .map(|tokens| tokens as u32);
        (prompt_tokens.is_some() || completion_tokens.is_some()).then_some(Usage {
            prompt_tokens,
            completion_tokens,
        })
    });
    Ok(ChatReply { content, usage })
}

/// POST 到 `{base_url}/chat/completions`。`api_key` 为 `None`（如 Ollama）时
/// 不带 `Authorization` 头。
pub async fn chat(
    _provider: &str,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    messages: &[ChatMessage],
    temperature: f32,
    max_tokens: u32,
) -> Result<ChatReply, AiError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .build()
        .map_err(|err| AiError::Io(err.to_string()))?;

    let mut request = client.post(endpoint(base_url)).json(&build_request(
        model,
        messages,
        temperature,
        max_tokens,
    ));
    if let Some(key) = api_key {
        request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {key}"));
    }

    let response = request.send().await.map_err(map_request_error)?;
    let status = response.status().as_u16();
    let body = response.text().await.map_err(map_request_error)?;
    if !(200..300).contains(&status) {
        return Err(AiError::Http(
            status,
            body.chars().take(ERROR_BODY_CHARS).collect(),
        ));
    }
    parse_reply(&body)
}

fn map_request_error(err: reqwest::Error) -> AiError {
    if err.is_timeout() {
        AiError::Timeout
    } else {
        AiError::Io(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_appends_and_normalizes() {
        assert_eq!(
            endpoint("https://api.x.com/v1"),
            "https://api.x.com/v1/chat/completions"
        );
        assert_eq!(
            endpoint("https://api.x.com/v1/"),
            "https://api.x.com/v1/chat/completions"
        );
        assert_eq!(
            endpoint(" http://localhost:11434/v1 "),
            "http://localhost:11434/v1/chat/completions"
        );
    }

    #[test]
    fn build_request_has_openai_shape() {
        let msgs = vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
        }];
        let req = build_request("m1", &msgs, 0.2, 64);
        assert_eq!(req["model"], "m1");
        assert_eq!(req["messages"][0]["role"], "user");
        assert_eq!(req["temperature"], 0.2);
        assert_eq!(req["max_tokens"], 64);
    }

    #[test]
    fn parse_reply_reads_content_and_usage() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"hello"}}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#;
        let reply = parse_reply(body).unwrap();
        assert_eq!(reply.content, "hello");
        assert_eq!(reply.usage.unwrap().prompt_tokens, Some(3));
    }

    #[test]
    fn parse_reply_rejects_missing_choices() {
        assert!(matches!(
            parse_reply(r#"{"error":"bad"}"#),
            Err(AiError::Parse(_))
        ));
    }

    #[test]
    fn chat_hits_a_mock_endpoint() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = r#"{"choices":[{"message":{"content":"pong"}}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let msgs = vec![ChatMessage {
            role: "user".into(),
            content: "ping".into(),
        }];
        let base = format!("http://{}/v1", addr);
        let reply =
            tauri::async_runtime::block_on(chat("custom", &base, "m", None, &msgs, 0.2, 16))
                .unwrap();
        assert_eq!(reply.content, "pong");
        server.join().unwrap();
    }
}
