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
    let client = super::http::client()?;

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

    /// 起一个本地 mock HTTP 端点：消费请求后调用 `write` 写响应。
    fn spawn_mock_server<F>(
        listener: std::net::TcpListener,
        write: F,
    ) -> std::thread::JoinHandle<()>
    where
        F: FnOnce(std::net::TcpStream) + Send + 'static,
    {
        std::thread::spawn(move || {
            use std::io::Read;
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            write(stream);
        })
    }

    const SSE_OK: &str =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";

    fn stream_params<'a>(base: &'a str, msgs: &'a [ChatMessage]) -> ChatParams<'a> {
        ChatParams {
            base_url: base,
            model: "m",
            api_key: None,
            messages: msgs,
            temperature: 0.2,
            max_tokens: 16,
            tools: None,
            disable_thinking: false,
            extra_body: &[],
        }
    }

    #[test]
    fn chat_stream_collects_deltas_in_order() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            let chunks = [
                "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"lo \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"world\",\"annotations\":[{\"url_citation\":{\"url\":\"https://example.com\",\"title\":\"Ex\"}}]}}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\n\n",
                "data: [DONE]\n\n",
            ];
            for c in chunks {
                stream.write_all(c.as_bytes()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let deltas = std::sync::Mutex::new(Vec::new());
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |text| {
                deltas.lock().unwrap().push(text.to_string());
            },
        ))
        .unwrap();
        let deltas = deltas.into_inner().unwrap();
        assert_eq!(deltas, vec!["Hel", "lo ", "world"]);
        assert_eq!(reply.content, "Hello world");
        assert_eq!(reply.citations.len(), 1);
        assert_eq!(reply.citations[0].url, "https://example.com");
        let usage = reply.usage.as_ref().unwrap();
        assert_eq!(usage.prompt_tokens, Some(3));
        assert_eq!(usage.completion_tokens, Some(2));
    }

    #[test]
    fn chat_stream_handles_split_data_line() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // 一个完整事件被拆到两次 write：第一次只写到一半，第二次补齐。
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"")
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
            stream.write_all(b"OK\"}}]}\n\ndata: [DONE]\n\n").unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let deltas = std::sync::Mutex::new(Vec::new());
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |text| {
                deltas.lock().unwrap().push(text.to_string());
            },
        ))
        .unwrap();
        assert_eq!(deltas.into_inner().unwrap(), vec!["OK"]);
        assert_eq!(reply.content, "OK");
    }

    #[test]
    fn chat_stream_reassembles_split_utf8_char() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // 「中」的 UTF-8 是 E4 B8 AD，拆在 E4 之后：第一次 write 以半个中文字符结尾，
        // 第二次补齐。buffer 必须保留不完整字节到下一轮，不能用 lossy 替换丢字。
        let first = b"data: {\"choices\":[{\"delta\":{\"content\":\"\xE4".to_vec();
        let rest = b"\xB8\xAD\"}}]}\n\ndata: [DONE]\n\n";
        let _server = spawn_mock_server(listener, move |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            stream.write_all(&first).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
            stream.write_all(rest).unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ))
        .unwrap();
        assert_eq!(reply.content, "中");
    }

    #[test]
    fn chat_stream_ignores_data_after_done() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n")
                .unwrap();
            stream.write_all(b"data: [DONE]\n\n").unwrap();
            // [DONE] 之后这段不该被消费。
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\n")
                .unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let deltas = std::sync::Mutex::new(Vec::new());
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |text| {
                deltas.lock().unwrap().push(text.to_string());
            },
        ))
        .unwrap();
        assert_eq!(deltas.into_inner().unwrap(), vec!["a"]);
        assert_eq!(reply.content, "a");
    }

    #[test]
    fn chat_stream_reports_server_error() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            stream
                .write_all(b"data: {\"error\":{\"message\":\"model overloaded\"}}\n\n")
                .unwrap();
            stream.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let err = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ))
        .unwrap_err();
        assert_eq!(err.to_string(), "服务端出错：model overloaded");
    }

    #[test]
    fn chat_stream_returns_empty_stream_for_non_sse_body() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // 端点忽略 stream 字段，回了一段普通 JSON（没有 data: 行）。
        let _server = spawn_mock_server(listener, |mut stream| {
            let body = "{\"choices\":[{\"message\":{\"content\":\"ignored\"}}]}";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let err = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ))
        .unwrap_err();
        assert!(matches!(err, AiError::EmptyStream), "got {err:?}");
    }

    #[test]
    fn chat_stream_rejects_oversized_response() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // 单块正文 > 4 MiB 上限。
        let huge = "a".repeat(crate::ai::http::MAX_BODY_BYTES + 1024);
        let _server = spawn_mock_server(listener, move |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            let chunk =
                format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{huge}\"}}}}]}}\n\n");
            stream.write_all(chunk.as_bytes()).unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let err = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ))
        .unwrap_err();
        assert!(err.to_string().contains("响应过大"), "got {err:?}");
    }

    #[test]
    fn server_error_ignores_null_and_empty_placeholders() {
        // A10：正常回复里带个空 error 字段不该被误判成生成失败。
        assert!(server_error_message(&serde_json::json!({"error": null})).is_none());
        assert!(server_error_message(&serde_json::json!({"error": ""})).is_none());
        assert!(server_error_message(&serde_json::json!({"error": {}})).is_none());
        assert!(server_error_message(&serde_json::json!({"error": {"message": ""}})).is_none());
        // 没有 error 字段也不算错。
        assert!(server_error_message(&serde_json::json!({"choices": []})).is_none());
        // 真有错误信息才算。
        assert_eq!(
            server_error_message(&serde_json::json!({"error": {"message": "overloaded"}})),
            Some("overloaded".to_string())
        );
        // 非空 error 字符串也认。
        assert_eq!(
            server_error_message(&serde_json::json!({"error": "rate limited"})),
            Some("rate limited".to_string())
        );
    }

    #[test]
    fn chat_stream_accepts_crlf_frame_separator() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // 有些 provider / 代理用 CRLF 换行：事件之间是 \r\n\r\n。
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\r\n\r\n")
                .unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\r\n\r\n")
                .unwrap();
            stream.write_all(b"data: [DONE]\r\n\r\n").unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ))
        .unwrap();
        assert_eq!(reply.content, "ab");
    }

    #[test]
    fn chat_stream_parses_event_without_trailing_blank_line() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // 部分实现不发最后结尾的空行：EOF 时缓冲区残留一个完整事件要补解析。
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"tail\"}}]}")
                .unwrap();
            // 注意：没有结尾的 \n\n，直接关连接。
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ))
        .unwrap();
        assert_eq!(reply.content, "tail");
    }

    #[test]
    fn chat_stream_skips_invalid_utf8_without_stalling() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // 第一个事件里夹带非法 UTF-8 字节：旧实现 from_utf8 失败会 break 内循环，
        // 导致 position 永远命中同一位置、永久卡死；新实现 lossy 替换后继续。
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"\xFF\xFE\"}}]}\n\n")
                .unwrap();
            stream
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n")
                .unwrap();
            stream.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ))
        .unwrap();
        assert!(reply.content.ends_with("ok"), "got {:?}", reply.content);
    }

    #[test]
    fn chat_stream_stops_early_when_cancel_flag_is_set() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::atomic::Ordering;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _server = spawn_mock_server(listener, |mut stream| {
            stream.write_all(SSE_OK.as_bytes()).unwrap();
            for _ in 0..20 {
                stream
                    .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n")
                    .unwrap();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            stream.write_all(b"data: [DONE]\n\n").unwrap();
        });
        let msgs = vec![ChatMessage::text("user", "ping")];
        let base = format!("http://{}/v1", addr);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_for_cb = cancel.clone();
        let deltas = std::sync::Mutex::new(Vec::new());
        // A2：收到第一个 delta 后置位取消，流应立即中止、返回已收到的部分（Ok，
        // 不降级回一次性请求）。
        let reply = tauri::async_runtime::block_on(chat_stream(
            stream_params(&base, &msgs),
            cancel.as_ref(),
            |text| {
                deltas.lock().unwrap().push(text.to_string());
                cancel_for_cb.store(true, Ordering::SeqCst);
            },
        ))
        .unwrap();
        let deltas = deltas.into_inner().unwrap();
        assert!(
            !deltas.is_empty(),
            "should have received at least one delta"
        );
        assert!(
            deltas.len() < 20,
            "stream should have stopped early, got {} deltas",
            deltas.len()
        );
        assert!(
            reply.content.chars().count() < 20,
            "reply should be partial, got {:?}",
            reply.content
        );
    }
}
