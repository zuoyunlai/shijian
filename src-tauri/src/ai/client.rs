//! OpenAI 兼容的 `/chat/completions` 客户端：请求构造、回复解析与 HTTP 调用。

use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::config::normalize_base_url;

/// 单条对话消息，字段名与 OpenAI 兼容接口一致。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: MessageContent,
}

impl ChatMessage {
    /// 纯文本消息。
    pub fn text(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: MessageContent::Text(content.into()),
        }
    }
}

/// 消息内容：纯文本，或 `text` / `image_url` 内容块。
///
/// 没有图片时序列化成**字符串**，与以前逐字节一致：所有纯文本路径（整理、
/// 待办、翻译、联网、测试连接、前端发来的历史）都不必为图片改动付出回归风险。
/// 只有真的要带图时才变成内容块数组。
#[derive(Clone, Debug, PartialEq)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

/// 一个内容块。请求方向只需要文本与图片两种。
#[derive(Clone, Debug, PartialEq)]
pub enum ContentPart {
    Text(String),
    /// 图片地址：`data:` URL，或智谱要求的裸 base64。
    Image(String),
}

impl From<String> for MessageContent {
    fn from(text: String) -> Self {
        MessageContent::Text(text)
    }
}

impl From<&str> for MessageContent {
    fn from(text: &str) -> Self {
        MessageContent::Text(text.to_string())
    }
}

impl MessageContent {
    /// 所有文本块拼成的正文；图片块不参与。
    ///
    /// 联网预检索要拿最后一条用户消息的正文当查询词，而带图的消息是数组
    /// 形式，不能只按字符串取。
    pub fn plain_text(&self) -> String {
        match self {
            MessageContent::Text(text) => text.clone(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    ContentPart::Text(text) => Some(text.as_str()),
                    ContentPart::Image(_) => None,
                })
                .collect(),
        }
    }

    /// 正文字符数（图片块不计）。
    pub fn chars(&self) -> usize {
        match self {
            MessageContent::Text(text) => text.chars().count(),
            MessageContent::Parts(parts) => parts
                .iter()
                .map(|part| match part {
                    ContentPart::Text(text) => text.chars().count(),
                    ContentPart::Image(_) => 0,
                })
                .sum(),
        }
    }

    /// 图片块数。
    pub fn image_count(&self) -> usize {
        match self {
            MessageContent::Text(_) => 0,
            MessageContent::Parts(parts) => parts
                .iter()
                .filter(|part| matches!(part, ContentPart::Image(_)))
                .count(),
        }
    }

    /// 图片载荷的字节数：base64 的长度就是请求体多出来的体积。
    pub fn image_bytes(&self) -> usize {
        match self {
            MessageContent::Text(_) => 0,
            MessageContent::Parts(parts) => parts
                .iter()
                .map(|part| match part {
                    ContentPart::Text(_) => 0,
                    ContentPart::Image(url) => url.len(),
                })
                .sum(),
        }
    }

    /// 追加图片块；纯文本消息就地升级成内容块数组。
    pub fn push_images(&mut self, urls: &[String]) {
        if urls.is_empty() {
            return;
        }
        let mut parts: Vec<ContentPart> = match self {
            MessageContent::Text(text) => {
                let text = std::mem::take(text);
                if text.is_empty() {
                    Vec::new()
                } else {
                    vec![ContentPart::Text(text)]
                }
            }
            MessageContent::Parts(parts) => std::mem::take(parts),
        };
        parts.extend(urls.iter().cloned().map(ContentPart::Image));
        *self = MessageContent::Parts(parts);
    }
}

impl Serialize for MessageContent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            MessageContent::Text(text) => serializer.serialize_str(text),
            MessageContent::Parts(parts) => parts.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MessageContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value {
            serde_json::Value::String(text) => Ok(MessageContent::Text(text)),
            // The frontend only ever sends strings; the array form exists so a
            // request we built ourselves round-trips (and so tests can read it
            // back). Unknown block types are dropped rather than fatal.
            serde_json::Value::Array(items) => Ok(MessageContent::Parts(
                items
                    .iter()
                    .filter_map(|item| match item.get("type")?.as_str()? {
                        "text" => Some(ContentPart::Text(item.get("text")?.as_str()?.into())),
                        "image_url" => Some(ContentPart::Image(
                            item.get("image_url")?.get("url")?.as_str()?.into(),
                        )),
                        _ => None,
                    })
                    .collect(),
            )),
            _ => Err(de::Error::custom("content 必须是字符串或内容块数组")),
        }
    }
}

impl Serialize for ContentPart {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = match self {
            ContentPart::Text(text) => serde_json::json!({"type": "text", "text": text}),
            ContentPart::Image(url) => {
                serde_json::json!({"type": "image_url", "image_url": {"url": url}})
            }
        };
        value.serialize(serializer)
    }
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
        return Err(AiError::ServerError(super::http::redact_secrets(message)));
    }
    let choice = value.get("choices").and_then(|choices| choices.get(0));
    let message = choice.and_then(|choice| choice.get("message"));
    let content = message
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| AiError::Parse(empty_content_reason(choice, message)))?;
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

/// 说清楚 `content` 为什么是空的。
///
/// 思考型模型（`deepseek-flash` 等）先写 `reasoning_content` 再写正文；预算
/// 被思考吃光时服务端仍回 200，正文为空、`finish_reason` 为 `length`。这种情况
/// 以前只说一句“格式无效”：技术上没错，但用户无从下手。
fn empty_content_reason(
    choice: Option<&serde_json::Value>,
    message: Option<&serde_json::Value>,
) -> String {
    let reason = choice
        .and_then(|choice| choice.get("finish_reason"))
        .and_then(|reason| reason.as_str())
        .unwrap_or_default();
    if reason != "length" {
        return INVALID_REPLY.into();
    }
    let only_thought = message
        .and_then(|message| message.get("reasoning_content"))
        .and_then(|text| text.as_str())
        .is_some_and(|text| !text.trim().is_empty());
    if only_thought {
        format!(
            "{INVALID_REPLY}：模型只输出了思考内容，正文被 max_tokens 截断（finish_reason=length）"
        )
    } else {
        format!("{INVALID_REPLY}：回复被 max_tokens 截断（finish_reason=length）")
    }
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
    let client = super::http::client()?;

    let mut request = super::http::with_timeout(
        client.post(endpoint(base_url)).json(&build_request(
            model,
            messages,
            temperature,
            max_tokens,
            tools,
            disable_thinking,
            extra_body,
        )),
        timeout,
    );
    if let Some(key) = api_key {
        request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {key}"));
    }

    let response = request.send().await.map_err(map_request_error)?;
    let status = response.status().as_u16();
    let body = super::http::read_body(response).await?;
    if !(200..300).contains(&status) {
        let snippet: String = body.chars().take(ERROR_BODY_CHARS).collect();
        return Err(AiError::Http(status, super::http::redact_secrets(&snippet)));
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
        let msgs = vec![ChatMessage::text("user", "hi")];
        let req = build_request("m1", &msgs, 0.2, 64, None, false, &[]);
        assert_eq!(req["model"], "m1");
        assert_eq!(req["messages"][0]["role"], "user");
        // A message without images is still the plain string form: the request
        // body of every text-only path must stay byte-for-byte what it was.
        assert_eq!(req["messages"][0]["content"], serde_json::json!("hi"));
        assert_eq!(req["temperature"], 0.2);
        assert_eq!(req["max_tokens"], 64);
        // No tools unless the caller declares them.
        assert!(req.get("tools").is_none());
    }

    #[test]
    fn extra_body_fields_land_at_the_top_level() {
        let msgs = vec![ChatMessage::text("user", "hi")];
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
        let msgs = vec![ChatMessage::text("user", "hi")];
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
    fn an_image_turns_the_content_into_text_and_image_blocks() {
        let mut message = ChatMessage::text("user", "这张图是什么");
        message
            .content
            .push_images(&["data:image/png;base64,QUJD".into()]);
        let req = build_request("glm-4v-plus", &[message], 0.2, 64, None, false, &[]);
        let content = &req["messages"][0]["content"];
        assert!(content.is_array(), "images need the block form");
        // Text first: the question is read before the picture.
        assert_eq!(content[0]["type"], serde_json::json!("text"));
        assert_eq!(content[0]["text"], serde_json::json!("这张图是什么"));
        assert_eq!(content[1]["type"], serde_json::json!("image_url"));
        assert_eq!(
            content[1]["image_url"]["url"],
            serde_json::json!("data:image/png;base64,QUJD")
        );
    }

    #[test]
    fn the_frontend_still_sends_plain_strings() {
        // The transcript crosses IPC as `{role, content: string}`; reading it
        // back must not require the block form.
        let messages: Vec<ChatMessage> =
            serde_json::from_str(r#"[{"role":"user","content":"hi"}]"#).unwrap();
        assert_eq!(messages[0].content, MessageContent::Text("hi".into()));
        assert_eq!(messages[0].content.plain_text(), "hi");
        // And a block message round-trips through JSON unchanged.
        let mut message = ChatMessage::text("user", "看图");
        message
            .content
            .push_images(&["data:image/png;base64,QUJD".into()]);
        let json = serde_json::to_string(&message).unwrap();
        let back: ChatMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back, message);
        assert_eq!(back.content.image_count(), 1);
        assert_eq!(back.content.plain_text(), "看图");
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
    fn an_empty_reply_says_why_it_was_empty() {
        // A thinking model whose whole budget went into reasoning: status 200,
        // empty content, `finish_reason: "length"`. Reported verbatim from
        // deepseek-flash with `max_tokens: 16`.
        let thought = r#"{"choices":[{"message":{"role":"assistant","content":"","reasoning_content":"The user said ping."},"finish_reason":"length"}],"usage":{"completion_tokens":16}}"#;
        match parse_reply(thought) {
            Err(AiError::Parse(message)) => {
                assert!(message.contains("思考内容"), "got {message}");
                assert!(message.contains("返回格式无效"));
            }
            other => panic!("expected Parse, got {other:?}"),
        }
        // A plain truncation keeps the shorter explanation.
        let truncated = r#"{"choices":[{"message":{"content":""},"finish_reason":"length"}]}"#;
        match parse_reply(truncated) {
            Err(AiError::Parse(message)) => {
                assert!(message.contains("max_tokens"), "got {message}");
                assert!(!message.contains("思考内容"));
            }
            other => panic!("expected Parse, got {other:?}"),
        }
        // Anything else stays the original one-liner.
        let filtered =
            r#"{"choices":[{"message":{"content":""},"finish_reason":"content_filter"}]}"#;
        assert_eq!(
            parse_reply(filtered).unwrap_err().to_string(),
            "返回格式无效：模型返回格式无效"
        );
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
        let msgs = vec![ChatMessage::text("user", "ping")];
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
