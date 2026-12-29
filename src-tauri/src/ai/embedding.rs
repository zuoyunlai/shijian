//! OpenAI 兼容的 `/embeddings` 客户端：请求构造、回复解析与 HTTP 调用。

use super::client::AiError;
use super::config::normalize_base_url;

/// 单次请求 60 秒超时，与聊天接口一致。
const TIMEOUT_SECS: u64 = 60;
/// 错误正文只保留开头这么多字符，避免把整页 HTML 塞进提示。
const ERROR_BODY_CHARS: usize = 300;
const INVALID_REPLY: &str = "模型返回格式无效";

/// `{base}/embeddings`；`base` 忽略首尾空白与结尾 `/`。
pub fn endpoint(base_url: &str) -> String {
    format!("{}/embeddings", normalize_base_url(base_url))
}

/// OpenAI 兼容的请求体：`{"model":…, "input":[…]}`。
pub fn build_request(model: &str, inputs: &[String]) -> serde_json::Value {
    serde_json::json!({
        "model": model,
        "input": inputs,
    })
}

/// 从回复 JSON 中取 `data[].embedding`，先按 `data[].index` 排序再返回。
/// 空 `data`、缺 `index`/`embedding`、向量为空，或 `index` 不是连续的
/// `0..len-1`（缺失或重复）都视为格式无效。
pub fn parse_reply(body: &str) -> Result<Vec<Vec<f32>>, AiError> {
    let invalid = || AiError::Parse(INVALID_REPLY.into());
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| invalid())?;
    let data = value
        .get("data")
        .and_then(|data| data.as_array())
        .filter(|data| !data.is_empty())
        .ok_or_else(invalid)?;

    let mut items: Vec<(u64, Vec<f32>)> = Vec::with_capacity(data.len());
    for item in data {
        let index = item
            .get("index")
            .and_then(|index| index.as_u64())
            .ok_or_else(invalid)?;
        let embedding = item
            .get("embedding")
            .and_then(|embedding| embedding.as_array())
            .filter(|embedding| !embedding.is_empty())
            .ok_or_else(invalid)?;
        let vector = embedding
            .iter()
            .map(|value| {
                value
                    .as_f64()
                    .map(|value| value as f32)
                    .filter(|value| value.is_finite())
                    .ok_or_else(invalid)
            })
            .collect::<Result<Vec<f32>, AiError>>()?;
        items.push((index, vector));
    }
    items.sort_by_key(|(index, _)| *index);
    // Indices must be exactly 0..len-1: a gap or duplicate would otherwise let a
    // vector be associated with the wrong input.
    if items
        .iter()
        .enumerate()
        .any(|(expected, (index, _))| *index != expected as u64)
    {
        return Err(invalid());
    }
    Ok(items.into_iter().map(|(_, vector)| vector).collect())
}

/// POST 到 `{base_url}/embeddings`。`api_key` 为 `None` 或空串时不带鉴权头。
pub async fn embed(
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    inputs: &[String],
) -> Result<Vec<Vec<f32>>, AiError> {
    let client = super::http::client_for(base_url)?;

    let mut request = super::http::with_timeout(
        client
            .post(endpoint(base_url))
            .json(&build_request(model, inputs)),
        TIMEOUT_SECS,
    );
    if let Some(key) = api_key.filter(|key| !key.is_empty()) {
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
    use super::super::client::AiError;
    use super::*;

    #[test]
    fn endpoint_appends_embeddings_and_normalizes() {
        assert_eq!(
            endpoint("https://api.x.com/v1"),
            "https://api.x.com/v1/embeddings"
        );
        assert_eq!(
            endpoint(" https://api.x.com/v1// "),
            "https://api.x.com/v1/embeddings"
        );
    }

    #[test]
    fn build_request_wraps_inputs() {
        let req = build_request("m", &["a".into(), "b".into()]);
        assert_eq!(req["model"], "m");
        assert_eq!(req["input"][0], "a");
        assert_eq!(req["input"][1], "b");
    }

    #[test]
    fn parse_reply_orders_by_index() {
        let body =
            r#"{"data":[{"index":1,"embedding":[3.0,4.0]},{"index":0,"embedding":[1.0,2.0]}]}"#;
        assert_eq!(
            parse_reply(body).unwrap(),
            vec![vec![1.0, 2.0], vec![3.0, 4.0]]
        );
    }

    #[test]
    fn parse_reply_rejects_missing_embeddings() {
        assert!(matches!(
            parse_reply(r#"{"data":[]}"#),
            Err(AiError::Parse(_))
        ));
        assert!(matches!(
            parse_reply(r#"{"data":[{"index":0}]}"#),
            Err(AiError::Parse(_))
        ));
        // A value that overflows f32 becomes infinite; it must not reach
        // cosine scoring as NaN.
        assert!(matches!(
            parse_reply(r#"{"data":[{"index":0,"embedding":[1e40]}]}"#),
            Err(AiError::Parse(_))
        ));
    }

    #[test]
    fn parse_reply_rejects_missing_or_duplicate_index() {
        // Missing index 1.
        assert!(matches!(
            parse_reply(
                r#"{"data":[{"index":0,"embedding":[1.0]},{"index":2,"embedding":[2.0]}]}"#
            ),
            Err(AiError::Parse(_))
        ));
        // Duplicate index 0.
        assert!(matches!(
            parse_reply(
                r#"{"data":[{"index":0,"embedding":[1.0]},{"index":0,"embedding":[2.0]}]}"#
            ),
            Err(AiError::Parse(_))
        ));
        // Contiguous 0,1 stays valid and is returned in index order.
        assert_eq!(
            parse_reply(
                r#"{"data":[{"index":1,"embedding":[2.0]},{"index":0,"embedding":[1.0]}]}"#
            )
            .unwrap(),
            vec![vec![1.0], vec![2.0]]
        );
    }

    #[test]
    fn embed_hits_a_mock_endpoint() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = r#"{"data":[{"index":0,"embedding":[0.5,0.25]}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let base = format!("http://{}/v1", addr);
        let vectors =
            tauri::async_runtime::block_on(embed(&base, "m", None, &["hello".into()])).unwrap();
        assert_eq!(vectors, vec![vec![0.5, 0.25]]);
        server.join().unwrap();
    }
}
