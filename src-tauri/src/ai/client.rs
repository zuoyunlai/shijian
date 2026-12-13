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
    /// 联网搜索时答案引用的来源（`message.annotations` 里的 `url_citation`）。
    pub citations: Vec<Citation>,
    /// 本次请求实际执行的搜索次数（`usage.server_tool_use.tool_search`）。
    pub searches: u32,
}

/// 答案引用的一条外部来源。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Citation {
    pub url: String,
    pub title: Option<String>,
}

/// 聊天命令可能返回的错误。
#[derive(Debug, Error)]
pub enum AiError {
    #[error("保险箱已锁定")]
    Locked,
    #[error("缺少 API key")]
    NoKey,
    #[error("服务商或接口地址已变更，请重新输入 API key")]
    ProviderMismatch,
    #[error("请求失败（{0}）：{1}")]
    Http(u16, String),
    /// 服务端在 HTTP 200 里返回 `{"error":...}`：生成中断，但状态码是成功的。
    #[error("服务端出错：{0}")]
    ServerError(String),
    #[error("请求超时")]
    Timeout,
    #[error("返回格式无效：{0}")]
    Parse(String),
    #[error("读写失败：{0}")]
    Io(String),
}

/// 联网请求要给服务端留出搜索的时间。
const TIMEOUT_SECS: u64 = 60;
/// 声明了服务端工具的请求要更久：搜索本身也要时间。
const WEB_TIMEOUT_SECS: u64 = 150;
/// 错误正文只保留开头这么多字符，避免把整页 HTML 塞进提示。
const ERROR_BODY_CHARS: usize = 300;
const INVALID_REPLY: &str = "模型返回格式无效";

/// `{base}/chat/completions`；`base` 忽略首尾空白与结尾 `/`。
pub fn endpoint(base_url: &str) -> String {
    format!("{}/chat/completions", normalize_base_url(base_url))
}

/// OpenAI 兼容的请求体。
///
/// `tools` 只在声明服务端工具时给出（DeepSeek 的 `deepseek_web_search` /
/// `deepseek_read_url`）；普通对话保持原来那四个字段。
pub fn build_request(
    model: &str,
    messages: &[ChatMessage],
    temperature: f32,
    max_tokens: u32,
    tools: Option<&[serde_json::Value]>,
    disable_thinking: bool,
    extra_body: &[(&str, serde_json::Value)],
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": model,
        "messages": messages,
        "temperature": temperature_number(temperature),
        "max_tokens": max_tokens,
    });
    if let Some(tools) = tools {
        body["tools"] = serde_json::Value::Array(tools.to_vec());
    }
    if disable_thinking {
        body["thinking"] = serde_json::json!({"type": "disabled"});
    }
    // 百炼这类厂商把搜索开关放在请求体顶层，而不是 `tools` 里。
    for (key, value) in extra_body {
        body[*key] = value.clone();
    }
    body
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

/// 从回复 JSON 中取 `choices[0].message.content`、可选 `usage`、引用与搜索次数。
pub fn parse_reply(body: &str) -> Result<ChatReply, AiError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|_| AiError::Parse(INVALID_REPLY.into()))?;
    // 生成中途失败时状态码仍是 200，错误在 body 里；不认这一层就会被当成
    // “格式无效”，用户只看到一句无从下手的话。
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(|text| text.as_str())
            .unwrap_or("未知错误");
        return Err(AiError::ServerError(message.to_string()));
    }
    let message = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"));
    let content = message
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AiError::Parse(INVALID_REPLY.into()))?;
    let citations = message
        .and_then(|message| message.get("annotations"))
        .and_then(|annotations| annotations.as_array())
        .map(|annotations| {
            annotations
                .iter()
                .filter_map(|annotation| annotation.get("url_citation"))
                .filter_map(|citation| {
                    Some(Citation {
                        url: citation.get("url")?.as_str()?.to_string(),
                        title: citation
                            .get("title")
                            .and_then(|title| title.as_str())
                            .map(str::to_string)
                            .filter(|title| !title.is_empty()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let usage = value.get("usage");
    let searches = usage
        .and_then(|usage| usage.get("server_tool_use"))
        .and_then(|use_| use_.get("tool_search"))
        .and_then(|count| count.as_u64())
        .unwrap_or(0) as u32;
    let usage = usage.and_then(|usage| {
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
    Ok(ChatReply {
        content,
        usage,
        citations,
        searches,
    })
}

/// POST 到 `{base_url}/chat/completions`。`api_key` 为 `None`（如 Ollama）时
/// 不带 `Authorization` 头。
/// 一次聊天请求的参数。参数较多，集中成结构体而不是长参数列表。
pub struct ChatParams<'a> {
    pub base_url: &'a str,
    pub model: &'a str,
    pub api_key: Option<&'a str>,
    pub messages: &'a [ChatMessage],
    pub temperature: f32,
    pub max_tokens: u32,
    /// 只有声明服务端工具时才给出。
    pub tools: Option<&'a [serde_json::Value]>,
    /// 显式关闭思考模式。
    ///
    /// 省略 `thinking` 时服务端**默认开启**思考；而思考 + `deepseek_web_search`
    /// 会变成“深度搜索”（反复搜索、开页、页内查找，最多约 20 步），一次问答能
    /// 拖到一两分钟。联网只要单次搜索，所以这里显式关掉。
    pub disable_thinking: bool,
    /// 顶层请求体补丁（百炼的 `enable_search` 等）。空表示不追加任何字段。
    pub extra_body: &'a [(&'a str, serde_json::Value)],
}

/// POST 到 `{base_url}/chat/completions`。`api_key` 为 `None`（如 Ollama）时
/// 不带 `Authorization` 头。
pub async fn chat(params: ChatParams<'_>) -> Result<ChatReply, AiError> {
    let ChatParams {
        base_url,
        model,
        api_key,
        messages,
        temperature,
        max_tokens,
        tools,
        disable_thinking,
        extra_body,
    } = params;
    // 搜索可能由工具触发，也可能由请求体字段触发（百炼），两者都要放宽超时。
    let searching = tools.is_some() || !extra_body.is_empty();
    let timeout = if searching {
        WEB_TIMEOUT_SECS
    } else {
        TIMEOUT_SECS
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout))
        .build()
        .map_err(|err| AiError::Io(err.to_string()))?;

    let mut request = client.post(endpoint(base_url)).json(&build_request(
        model,
        messages,
        temperature,
        max_tokens,
        tools,
        disable_thinking,
        extra_body,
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
        let req = build_request("m1", &msgs, 0.2, 64, None, false, &[]);
        assert_eq!(req["model"], "m1");
        assert_eq!(req["messages"][0]["role"], "user");
        assert_eq!(req["temperature"], 0.2);
        assert_eq!(req["max_tokens"], 64);
        // No tools unless the caller declares them.
        assert!(req.get("tools").is_none());
    }

    #[test]
    fn extra_body_fields_land_at_the_top_level() {
        let msgs = vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
        }];
        // 百炼把搜索开关放在顶层；放错层级（塞进 tools）会被拒。
        let extra = [("enable_search", serde_json::json!(true))];
        let req = build_request("qwen-plus", &msgs, 0.2, 64, None, false, &extra);
        assert_eq!(req["enable_search"], serde_json::json!(true));
        assert!(req.get("tools").is_none(), "no tools should be sent");

        // 不搜索时不能留下 false 或空对象的痕迹。
        let plain = build_request("qwen-plus", &msgs, 0.2, 64, None, false, &[]);
        assert!(plain.get("enable_search").is_none());
    }

    #[test]
    fn web_tools_are_declared_only_when_asked() {
        let msgs = vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
        }];
        let tools = vec![serde_json::json!({
            "type": "deepseek_web_search",
            "name": "deepseek_web_search",
        })];
        let req = build_request("deepseek-flash", &msgs, 0.2, 64, Some(&tools), true, &[]);
        assert_eq!(req["model"], "deepseek-flash");
        assert_eq!(req["tools"][0]["type"], "deepseek_web_search");
        // Thinking has to be switched off explicitly, otherwise the service runs
        // deep thinking search (many searches and page opens) instead of one.
        assert_eq!(req["thinking"]["type"], "disabled");
    }

    #[test]
    fn parse_reply_reads_content_and_usage() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"hello"}}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#;
        let reply = parse_reply(body).unwrap();
        assert_eq!(reply.content, "hello");
        assert_eq!(reply.usage.unwrap().prompt_tokens, Some(3));
        assert!(reply.citations.is_empty());
        assert_eq!(reply.searches, 0);
    }

    #[test]
    fn parse_reply_reads_citations_and_search_count() {
        // Shape taken from the Web Tools docs (Chat Completions section).
        let body = r#"{
            "choices":[{"message":{
                "role":"assistant",
                "content":"上海今天多云。",
                "annotations":[
                    {"type":"url_citation","url_citation":{"url":"https://example.com/a","title":"Example A","start_index":0,"end_index":4}},
                    {"type":"url_citation","url_citation":{"url":"https://example.com/b","title":""}}
                ]
            }}],
            "usage":{"prompt_tokens":10,"completion_tokens":5,"server_tool_use":{"tool_search":2,"tool_fetch":0}}
        }"#;
        let reply = parse_reply(body).unwrap();
        assert_eq!(reply.searches, 2);
        assert_eq!(reply.citations.len(), 2);
        assert_eq!(reply.citations[0].url, "https://example.com/a");
        assert_eq!(reply.citations[0].title.as_deref(), Some("Example A"));
        // An empty title is dropped rather than rendered as a blank link.
        assert_eq!(reply.citations[1].title, None);
    }

    #[test]
    fn a_200_body_with_an_error_is_a_server_error() {
        // The API reports a mid-generation failure with status 200.
        let body = r#"{"error":{"type":"api_error","message":"The model failed to generate a complete response. Please retry."},"usage":{}}"#;
        match parse_reply(body) {
            Err(AiError::ServerError(message)) => assert!(message.contains("retry")),
            other => panic!("expected ServerError, got {other:?}"),
        }
    }

    #[test]
    fn parse_reply_rejects_missing_choices() {
        assert!(matches!(
            parse_reply(r#"{"choices":[]}"#),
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
        let reply = tauri::async_runtime::block_on(chat(ChatParams {
            base_url: &base,
            model: "m",
            api_key: None,
            messages: &msgs,
            temperature: 0.2,
            max_tokens: 16,
            tools: None,
            disable_thinking: false,
            extra_body: &[],
        }))
        .unwrap();
        assert_eq!(reply.content, "pong");
        server.join().unwrap();
    }
}
