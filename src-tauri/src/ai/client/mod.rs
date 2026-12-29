//! OpenAI 兼容的 `/chat/completions` 客户端：请求构造、回复解析与 HTTP 调用。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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
    /// 流式响应结束但正文为空：端点可能忽略了 `stream` 字段回了非 SSE 内容，
    /// 或生成被截断在第一个字之前。调用方据此降级回一次性请求。
    #[error("流式响应无正文")]
    EmptyStream,
    #[error("读写失败：{0}")]
    Io(String),
}

impl AiError {
    /// 是否属于「值得重试」的瞬时失败：限流（429）、服务端错误（5xx）、超时、
    /// 以及网络层 IO 异常。用于决定失败时是否保留已有向量 / 退避重试，而不是
    /// 直接删掉好数据。
    pub fn is_retryable(&self) -> bool {
        match self {
            AiError::Http(status, _) => *status == 429 || (500..600).contains(status),
            AiError::Timeout => true,
            AiError::Io(_) => true,
            AiError::ServerError(_) => true,
            AiError::EmptyStream
            | AiError::Parse(_)
            | AiError::NoKey
            | AiError::ProviderMismatch
            | AiError::Locked => false,
        }
    }
}

/// 联网请求要给服务端留出搜索的时间。
const TIMEOUT_SECS: u64 = 60;
/// 声明了服务端工具的请求要更久：搜索本身也要时间。
const WEB_TIMEOUT_SECS: u64 = 150;
/// 错误正文只保留开头这么多字符，避免把整页 HTML 塞进提示。
const ERROR_BODY_CHARS: usize = 300;
const INVALID_REPLY: &str = "模型返回格式无效";
/// 流式「分块空闲超时」：两块之间超过这么久没新数据就认为服务端卡死。
/// 长回复只要持续有块就不会超时；卡死时返回已收到的部分而不是一直挂起。
const STREAM_IDLE_SECS: u64 = 30;
/// 联网/工具调用时第一块可能要等搜索，空闲阈值放宽。
const STREAM_WEB_IDLE_SECS: u64 = 90;
/// 取消标志的轮询间隔：前端取消后最多这么久中止读取。
const STREAM_CANCEL_POLL_MS: u64 = 200;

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
    if let Some(message) = server_error_message(&value) {
        return Err(AiError::ServerError(super::http::redact_secrets(&message)));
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
        .map(parse_citations)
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
///
/// 派生 `Copy`：流式失败降级时要把同一组参数再喂给一次性 [`chat`]，字段全是
/// 引用 / 标量，复制零成本。
#[derive(Copy, Clone)]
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

/// 构造一条 `/chat/completions` 请求（不含发送）。`stream` 为真时在请求体里
/// 加 `"stream": true`，供 [`chat_stream`] 逐块解析。
///
/// `chat` 与 `chat_stream` 共享这段构造：超时、鉴权头、请求体形状必须一致，
/// 否则两条路径会悄悄漂移（比如一边忘了带 `tools`）。
fn prepare_request(
    params: &ChatParams<'_>,
    stream: bool,
) -> Result<reqwest::RequestBuilder, AiError> {
    // 搜索可能由工具触发，也可能由请求体字段触发（百炼），两者都要放宽超时。
    let searching = params.tools.is_some() || !params.extra_body.is_empty();
    let timeout = if searching {
        WEB_TIMEOUT_SECS
    } else {
        TIMEOUT_SECS
    };
    let client = super::http::client_for(params.base_url)?;

    let mut body = build_request(
        params.model,
        params.messages,
        params.temperature,
        params.max_tokens,
        params.tools,
        params.disable_thinking,
        params.extra_body,
    );
    if stream {
        body["stream"] = serde_json::json!(true);
    }
    let mut request = client.post(endpoint(params.base_url)).json(&body);
    if !stream {
        // Non-streaming responses are read in full under one total deadline.
        // Streaming uses a per-chunk idle timeout in `chat_stream` instead:
        // reqwest's request timeout covers the whole response body, so a long
        // but healthy stream would otherwise be cut off at 60s/150s.
        request = super::http::with_timeout(request, timeout);
    }
    if let Some(key) = params.api_key {
        request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {key}"));
    }
    Ok(request)
}

/// POST 到 `{base_url}/chat/completions`，一次性读取完整回复。`api_key` 为
/// `None`（如 Ollama）时不带 `Authorization` 头。
pub async fn chat(params: ChatParams<'_>) -> Result<ChatReply, AiError> {
    let response = prepare_request(&params, false)?
        .send()
        .await
        .map_err(map_request_error)?;
    let status = response.status().as_u16();
    let body = super::http::read_body(response).await?;
    if !(200..300).contains(&status) {
        let snippet: String = body.chars().take(ERROR_BODY_CHARS).collect();
        return Err(AiError::Http(status, super::http::redact_secrets(&snippet)));
    }
    parse_reply(&body)
}

/// POST 到 `{base_url}/chat/completions` 并逐块解析 SSE：每收到一段正文增量
/// 就调一次 `on_delta`，结束时返回聚合后的完整 [`ChatReply`]（citations /
/// usage 一并补齐，供调用方做权威回填）。
///
/// 解析规则只认 OpenAI 兼容形状：事件以空行分隔，`data:` 行是 JSON，增量在
/// `choices[0].delta.content`，`data: [DONE]` 结束。所有 provider 都走同一端点
/// 形状（见 `capability` 模块），所以这里不需要协议分流。
///
/// 返回 [`AiError::EmptyStream`] 时表示流结束但正文为空——端点多半忽略了
/// `stream` 字段回了非 SSE 内容，调用方应据此降级回一次性 [`chat`]。
///
/// `cancel` 被置位时立即停止读取并返回已收到的部分（哪怕为空），**不**返回
/// `EmptyStream`，从而避免调用方把「用户主动取消」误判成降级、继续发一次性请求计费。
pub async fn chat_stream(
    params: ChatParams<'_>,
    cancel: &AtomicBool,
    mut on_delta: impl FnMut(&str),
) -> Result<ChatReply, AiError> {
    // Bound only the wait for response headers in streaming mode; the body is
    // governed by the idle timeout in the read loop below.
    let searching = params.tools.is_some() || !params.extra_body.is_empty();
    let header_timeout = Duration::from_secs(if searching {
        WEB_TIMEOUT_SECS
    } else {
        TIMEOUT_SECS
    });
    let mut response = tokio::time::timeout(header_timeout, prepare_request(&params, true)?.send())
        .await
        .map_err(|_| AiError::Timeout)?
        .map_err(map_request_error)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        // 非 2xx 的错误体可能是一段 JSON/HTML，读完取 snippet（与 chat 一致）。
        let body = super::http::read_body(response).await?;
        let snippet: String = body.chars().take(ERROR_BODY_CHARS).collect();
        return Err(AiError::Http(status, super::http::redact_secrets(&snippet)));
    }

    let mut content = String::new();
    let mut citations: Vec<Citation> = Vec::new();
    let mut usage: Option<Usage> = None;
    let mut searches: u32 = 0;
    // 累积未消费的原始字节。SSE 事件以空行（\n\n）分隔，粘包时余数留到下一轮；
    // 用字节而非 String 累积，避免 chunk 边界切断多字节 UTF-8 字符。
    let mut buffer: Vec<u8> = Vec::new();
    let mut received: usize = 0;
    let mut done = false;
    let mut cancelled = false;
    // 流式用「分块空闲超时」替代整请求超时：长回复只要持续有块就不超时；
    // 服务端卡死（不再发块）时返回已收到的部分，而不是一直挂起等总超时。
    let searching = params.tools.is_some() || !params.extra_body.is_empty();
    let idle = Duration::from_secs(if searching {
        STREAM_WEB_IDLE_SECS
    } else {
        STREAM_IDLE_SECS
    });

    loop {
        if cancel.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        // 三路 select：下一块、空闲超时、取消轮询。取消轮询让前端取消能在
        // 数百毫秒内中止读取，而不必等下一块（可能永远不来）才发现。
        let chunk = tokio::select! {
            chunk = response.chunk() => {
                match chunk {
                    Ok(Some(bytes)) => Some(bytes),
                    Ok(None) => None,
                    Err(err) => return Err(AiError::Io(err.to_string())),
                }
            }
            _ = tokio::time::sleep(idle) => {
                if content.is_empty() {
                    return Err(AiError::Timeout);
                }
                return Ok(ChatReply { content, usage, citations, searches });
            }
            _ = async {
                while !cancel.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(STREAM_CANCEL_POLL_MS)).await;
                }
            } => {
                cancelled = true;
                break;
            }
        };
        let Some(chunk) = chunk else {
            break;
        };
        received += chunk.len();
        if received > super::http::MAX_BODY_BYTES {
            return Err(AiError::Parse(format!(
                "响应过大（超过 {} 字节）",
                super::http::MAX_BODY_BYTES
            )));
        }
        buffer.extend_from_slice(&chunk);
        // 兼容 CRLF / CR 换行：统一成 LF 后再找 \n\n 事件分隔。末尾单独的
        // `\r` 先保留，等下一块看它是否紧跟 `\n`；否则跨块的 CRLF 会被归一成
        // `\n` + `\n`（人为制造事件分隔，劈裂一个多行 data 事件）。
        normalize_line_endings_partial(&mut buffer);
        // 消费所有完整事件（以 \n\n 结尾）。
        while let Some(sep) = buffer.windows(2).position(|w| w == b"\n\n") {
            // sep 之前的字节已全部到达（分隔符都到了，前面不可能缺字节），
            // 所以 from_utf8 失败只可能是真·非法字节：用 lossy 替换而不是 break，
            // 否则非法字节会让 `position` 永远命中同一位置、循环永久卡死。
            let event = String::from_utf8_lossy(&buffer[..sep]).into_owned();
            buffer.drain(..sep + 2);
            if process_sse_event(
                &event,
                &mut content,
                &mut citations,
                &mut usage,
                &mut searches,
                &mut on_delta,
            )? {
                done = true;
                break;
            }
        }
        if done {
            break;
        }
    }

    // 流正常结束但缓冲区还残留一个没有尾部空行的事件：部分实现不发最后的
    // \n\n，补解析一次避免丢正文（仅限未取消、未收到 [DONE] 的情况）。
    if !done && !cancelled && !buffer.is_empty() {
        normalize_line_endings(&mut buffer);
        let tail = String::from_utf8_lossy(&buffer).into_owned();
        let event = tail.trim_end_matches(&['\n', '\r'][..]);
        if !event.trim().is_empty() {
            let _ = process_sse_event(
                event,
                &mut content,
                &mut citations,
                &mut usage,
                &mut searches,
                &mut on_delta,
            );
        }
    }

    // 取消时直接返回已收到的部分（哪怕为空），绝不降级回一次性请求继续计费。
    if !cancelled && content.is_empty() {
        // 没有正文：端点多半忽略了 stream 回了非 SSE 内容，或生成在第一个字
        // 之前就断了。让调用方降级回一次性请求。
        return Err(AiError::EmptyStream);
    }
    Ok(ChatReply {
        content,
        usage,
        citations,
        searches,
    })
}

/// 把缓冲区里的 CRLF（`\r\n`）和裸 CR（`\r`）都归一成 LF（`\n`），这样后续只需
/// 按 `\n\n` 切事件。某些 provider / 代理会用 CRLF 甚至老 Mac 风格的 CR 换行。
fn normalize_line_endings(buffer: &mut Vec<u8>) {
    if !buffer.contains(&b'\r') {
        return;
    }
    let mut out = Vec::with_capacity(buffer.len());
    let mut i = 0;
    while i < buffer.len() {
        match buffer[i] {
            b'\r' => {
                out.push(b'\n');
                if i + 1 < buffer.len() && buffer[i + 1] == b'\n' {
                    i += 2; // \r\n → 单个 \n
                } else {
                    i += 1; // 裸 \r → \n
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    *buffer = out;
}

/// Like [`normalize_line_endings`], but leaves a single trailing `\r` intact so
/// a CRLF split across two chunks is still recognised as one line break.
fn normalize_line_endings_partial(buffer: &mut Vec<u8>) {
    let trailing_cr = buffer.last() == Some(&b'\r');
    let end = buffer.len() - usize::from(trailing_cr);
    let mut out = Vec::with_capacity(buffer.len());
    let mut i = 0;
    while i < end {
        match buffer[i] {
            b'\r' => {
                out.push(b'\n');
                if i + 1 < end && buffer[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    if trailing_cr {
        out.push(b'\r');
    }
    *buffer = out;
}

/// 解析一个 SSE 事件（空行分隔的一块，不含尾部空行）。返回 `true` 表示遇到了
/// `data: [DONE]`，调用方应结束读取。
fn process_sse_event(
    event: &str,
    content: &mut String,
    citations: &mut Vec<Citation>,
    usage: &mut Option<Usage>,
    searches: &mut u32,
    on_delta: &mut impl FnMut(&str),
) -> Result<bool, AiError> {
    // 收集本事件所有 `data:` 行的值。SSE 规范允许多个 data 行，按 \n 拼接；
    // OpenAI 兼容实现通常每个事件一个 data，但拼接逻辑按规范来不会错。
    let mut data = String::new();
    for line in event.lines() {
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        // `data:` 后规范允许一个可选空格。
        let value = rest.strip_prefix(' ').unwrap_or(rest);
        if !data.is_empty() {
            data.push('\n');
        }
        data.push_str(value);
    }
    if data.is_empty() {
        return Ok(false);
    }
    if data == "[DONE]" {
        return Ok(true);
    }
    let value: serde_json::Value = match serde_json::from_str(&data) {
        Ok(v) => v,
        // 无法解析的 data 行（如心跳注释）忽略，不让整个流报废。
        Err(_) => return Ok(false),
    };
    // 生成中途失败：状态码 200 但 body 带 `error`，与 parse_reply 同一道闸门。
    if let Some(message) = server_error_message(&value) {
        return Err(AiError::ServerError(super::http::redact_secrets(&message)));
    }
    let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
        return Ok(false);
    };
    let Some(delta) = choice.get("delta") else {
        return Ok(false);
    };
    if let Some(text) = delta
        .get("content")
        .and_then(|c| c.as_str())
        .filter(|t| !t.is_empty())
    {
        content.push_str(text);
        on_delta(text);
    }
    // 引用（联网搜索）：delta.annotations 里的 url_citation，与非流式同一解析。
    if let Some(annotations) = delta.get("annotations") {
        citations.extend(parse_citations(annotations));
    }
    // usage：部分实现把用量放在最后一个 chunk。
    if let Some(u) = value.get("usage") {
        let prompt_tokens = u
            .get("prompt_tokens")
            .and_then(|t| t.as_u64())
            .map(|t| t as u32);
        let completion_tokens = u
            .get("completion_tokens")
            .and_then(|t| t.as_u64())
            .map(|t| t as u32);
        if prompt_tokens.is_some() || completion_tokens.is_some() {
            *usage = Some(Usage {
                prompt_tokens,
                completion_tokens,
            });
        }
        if let Some(count) = u
            .get("server_tool_use")
            .and_then(|s| s.get("tool_search"))
            .and_then(|c| c.as_u64())
        {
            *searches = count as u32;
        }
    }
    Ok(false)
}

/// 从 200 响应体里的 `{"error": {"message": ...}}` 取出错误文案；没有则 None。
/// 非流式（parse_reply）与流式共用同一判定，避免一边认一边不认。
///
/// 只有「真的有错误」才返回 Some：`error: null`、`error: ""`、`error: {}` 或
/// `error: {"message": ""}` 这些占位字段都忽略——否则某些 provider 在正常回复里
/// 带个空 `error` 字段会被误判成生成失败，把已有正文丢弃。
fn server_error_message(value: &serde_json::Value) -> Option<String> {
    let error = value.get("error")?;
    // null / 空字符串 / 空数组 / 空对象都不算错误。
    if error.is_null() {
        return None;
    }
    if let Some(s) = error.as_str() {
        let s = s.trim();
        return if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        };
    }
    if let Some(obj) = error.as_object() {
        if obj.is_empty() {
            return None;
        }
        let message = obj
            .get("message")
            .and_then(|m| m.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        if let Some(m) = message {
            return Some(m.to_string());
        }
        // message 缺失但对象里有别的非空字段（type/code 等）：算错误，给个兜底文案。
        if obj.iter().any(|(_, v)| {
            v.as_str()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(!v.is_null())
        }) {
            return Some("未知错误".to_string());
        }
        return None;
    }
    // 数字 / 布尔等其它非空标量：也当作错误信号，兜底文案。
    Some("未知错误".to_string())
}

/// 从一条 annotations 数组解析 url_citation 列表。非流式 message.annotations
/// 与流式 delta.annotations 结构相同，共用此函数保证两边行为一致。
fn parse_citations(annotations: &serde_json::Value) -> Vec<Citation> {
    annotations
        .as_array()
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
        .unwrap_or_default()
}

fn map_request_error(err: reqwest::Error) -> AiError {
    if err.is_timeout() {
        AiError::Timeout
    } else {
        AiError::Io(err.to_string())
    }
}

#[cfg(test)]
mod tests;
