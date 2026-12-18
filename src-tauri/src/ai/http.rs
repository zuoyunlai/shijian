//! Shared HTTP plumbing for every AI request.
//!
//! Three call sites (`client`, `embedding`, `kimi`) used to build their own
//! `reqwest::Client` per request. Each build is a fresh TLS setup and a fresh
//! connection pool, so a chat that needs a search performed a handshake for
//! the chat, another for the search, and another for every follow-up. One
//! pooled client removes that; the per-call deadline moves onto the request
//! instead of the client.
//!
//! The response body is also read through a cap: a provider that answers with
//! a few megabytes of HTML would otherwise be copied into a `String` in full
//! before the error path trimmed it to 300 characters.

use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

use super::client::AiError;

/// Cap on a reply body. Real replies are kilobytes; anything past this is not
/// a completion we can use.
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// The pooled client every AI request goes through.
///
/// No client-level timeout: chat needs 60s, a search 150s, and one client
/// cannot carry both. Each request sets its own deadline.
pub fn client() -> Result<&'static reqwest::Client, AiError> {
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let built = reqwest::Client::builder()
        // Bound TCP/TLS establishment for every request; streaming requests
        // have no total-request timeout (only the per-chunk idle timeout in
        // `chat_stream`), so without this a dead host could hang forever.
        .connect_timeout(Duration::from_secs(20))
        // A redirect chain to an unexpected host is not something a fixed
        // endpoint should produce; following it would send the API key to a
        // third party.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| AiError::Io(err.to_string()))?;
    // A concurrent first call may win the race; either client is equivalent.
    Ok(CLIENT.get_or_init(|| built))
}

/// Reads the body as text, refusing anything past [`MAX_BODY_BYTES`].
///
/// The cap is checked through `content-length` first (cheap) and again on every
/// streamed chunk: `Response::bytes` would buffer the whole body before the
/// caller ever gets to check its size.
pub async fn read_body(mut response: reqwest::Response) -> Result<String, AiError> {
    if let Some(length) = response.content_length()
        && length > MAX_BODY_BYTES as u64
    {
        return Err(AiError::Parse(format!(
            "响应过大（{length} 字节，上限 {MAX_BODY_BYTES}）"
        )));
    }
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > MAX_BODY_BYTES {
                    return Err(AiError::Parse(format!(
                        "响应过大（超过 {MAX_BODY_BYTES} 字节）"
                    )));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(err) => return Err(AiError::Io(err.to_string())),
        }
    }
    // Providers are expected to answer in UTF-8; a body that is not is not a
    // reply we can read, and must not panic the command.
    String::from_utf8(bytes).map_err(|_| AiError::Parse("响应不是 UTF-8 文本".into()))
}

/// Applies a per-request deadline to a request builder.
pub fn with_timeout(request: reqwest::RequestBuilder, seconds: u64) -> reqwest::RequestBuilder {
    request.timeout(Duration::from_secs(seconds))
}

/// Redacts credential-shaped text from an error body before it reaches the UI
/// or a log line. Providers occasionally echo part of the Authorization header
/// in their error descriptions.
pub fn redact_secrets(text: &str) -> String {
    static SECRET: OnceLock<Regex> = OnceLock::new();
    let re = SECRET.get_or_init(|| {
        Regex::new(
            r"(?i)(sk-[A-Za-z0-9_-]{8,}|gh[pousr]_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|Bearer\s+[A-Za-z0-9._~+/=-]+)",
        )
        .expect("secret regex is valid")
    });
    re.replace_all(text, "[redacted]").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_is_shared_rather_than_rebuilt() {
        let first = client().unwrap();
        let second = client().unwrap();
        assert!(std::ptr::eq(first, second));
    }

    #[test]
    fn the_body_cap_is_the_documented_size() {
        // The two checks in `read_body` compare against this constant; pin it
        // so a future edit cannot quietly move the limit.
        assert_eq!(MAX_BODY_BYTES, 4 * 1024 * 1024);
    }

    #[test]
    fn error_bodies_do_not_echo_credentials() {
        let raw = "bad request: key sk-abcdefgh12345678 and Bearer tok.abc.def";
        let clean = redact_secrets(raw);
        assert!(!clean.contains("sk-abcdefgh"));
        assert!(!clean.contains("tok.abc.def"));
        assert!(clean.contains("[redacted]"));
    }
}
