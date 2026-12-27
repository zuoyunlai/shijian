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
    let filtered = r#"{"choices":[{"message":{"content":""},"finish_reason":"content_filter"}]}"#;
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
fn spawn_mock_server<F>(listener: std::net::TcpListener, write: F) -> std::thread::JoinHandle<()>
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
        let chunk = format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{huge}\"}}}}]}}\n\n");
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
