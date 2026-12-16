//! Behaviour tests for the LAN page.
//!
//! These speak HTTP to a real socket: the subnet check, the token check, the
//! body limit and "stop releases the port" are all properties of the wire, not
//! of a helper function, so testing them through the server is the only honest
//! way to know they hold.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::addr::LanInterface;
use super::server::{
    LanServer, NoteSink, PAIRING_TTL, TOKEN_IDLE_TTL, age_pairing_for_tests, age_tokens_for_tests,
    start_for_tests,
};
use crate::core::LanCapture;

/// `127.0.0.0/8`: the test peer is "inside" the subnet the server claims.
const LOOPBACK_SUBNET: LanInterface = LanInterface {
    ip: Ipv4Addr::LOCALHOST,
    prefix_len: 8,
};

/// A subnet the loopback peer is *not* part of, to stand in for a device on a
/// different network.
const FOREIGN_SUBNET: LanInterface = LanInterface {
    ip: Ipv4Addr::new(192, 168, 1, 5),
    prefix_len: 24,
};

/// A sink that records what was written, so tests can assert on the text the
/// server handed to the note layer.
fn recording_sink() -> (NoteSink, Arc<Mutex<Vec<String>>>) {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let recorder = seen.clone();
    let sink: NoteSink = Arc::new(move |text: &str| {
        recorder
            .lock()
            .expect("recorder lock")
            .push(text.to_owned());
        Ok(LanCapture::Created {
            rel_path: "notes/01TEST.md".into(),
        })
    });
    (sink, seen)
}

fn start(interface: LanInterface) -> (LanServer, Arc<Mutex<Vec<String>>>) {
    let (sink, seen) = recording_sink();
    let server = start_for_tests(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        interface,
        sink,
    )
    .expect("the test server binds an ephemeral loopback port");
    (server, seen)
}

fn address(server: &LanServer) -> SocketAddr {
    server
        .status()
        .address
        .parse()
        .expect("the status carries the bound address")
}

/// One request, one response: the server sends `Connection: close`, so reading
/// to EOF is enough.
fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let host = addr.to_string();
    request_with_host(addr, &host, method, path, headers, body)
}

/// Like [`request`] but lets the caller override the `Host` header — used to
/// exercise the DNS-rebinding guard (V3).
fn request_with_host(
    addr: SocketAddr,
    host: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).expect("write head");
    if !body.is_empty() {
        stream.write_all(body.as_bytes()).expect("write body");
    }
    let mut response = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => response.extend_from_slice(&chunk[..read]),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    (status, text)
}

fn pair(addr: SocketAddr, code: &str) -> (u16, String) {
    // 模拟手机页面的同源 fetch：Content-Type 为 application/json，Origin 指向监听地址。
    let origin = format!("http://{addr}");
    request(
        addr,
        "POST",
        "/api/pair",
        &[
            ("Content-Type", "application/json"),
            ("Origin", origin.as_str()),
        ],
        &format!("{{\"code\":\"{code}\"}}"),
    )
}

fn current_code(server: &LanServer) -> String {
    server
        .status()
        .pairing_code
        .expect("a fresh server always has a pairing code")
}

fn token_of(response: &str) -> String {
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .expect("a response with a body");
    let json: serde_json::Value = serde_json::from_str(body).expect("JSON response");
    json["token"].as_str().expect("token field").to_owned()
}

fn send(addr: SocketAddr, token: &str, text: &str) -> (u16, String) {
    let origin = format!("http://{addr}");
    request(
        addr,
        "POST",
        "/api/notes",
        &[
            ("Authorization", &format!("Bearer {token}")),
            ("Content-Type", "application/json"),
            ("Origin", origin.as_str()),
        ],
        &format!(
            "{{\"text\":{}}}",
            serde_json::Value::String(text.to_owned())
        ),
    )
}

#[test]
fn the_page_is_served_to_the_local_subnet() {
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let (status, body) = request(address(&server), "GET", "/", &[], "");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("配对码"), "the page is bilingual: {body}");
    assert!(body.contains("Pairing code"), "{body}");
    assert!(
        body.contains("no-store"),
        "the page must not be cached on the phone"
    );
    server.stop();
}

#[test]
fn a_peer_outside_the_subnet_is_refused_before_anything_else() {
    // The listener is on loopback, but the server believes it serves
    // 192.168.1.0/24 — exactly the situation of a device from another network
    // reaching the port.
    let (mut server, seen) = start(FOREIGN_SUBNET);
    let addr = address(&server);

    let (status, body) = request(addr, "GET", "/", &[], "");
    assert_eq!(status, 403, "{body}");
    assert!(body.contains("网段"), "{body}");

    // The write endpoint is behind the same guard.
    let (status, _) = request(
        addr,
        "POST",
        "/api/notes",
        &[("Authorization", "Bearer whatever")],
        "{\"text\":\"hi\"}",
    );
    assert_eq!(status, 403);
    assert!(seen.lock().unwrap().is_empty(), "nothing may be written");
    server.stop();
}

#[test]
fn pairing_needs_the_code_and_the_code_works_only_once() {
    let (mut server, seen) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);

    let (status, body) = pair(addr, "000000");
    assert_eq!(status, 403, "{body}");
    assert_eq!(server.status().devices, 0, "a failure issues no token");

    let (status, body) = pair(addr, &code);
    assert_eq!(status, 200, "{body}");
    let token = token_of(&body);
    assert_eq!(token.len(), 64, "a 256-bit token in hex");
    assert!(server.status().pairing_code.is_none(), "the code is spent");
    assert_eq!(server.status().devices, 1);

    // The same code cannot pair a second device.
    let (status, body) = pair(addr, &code);
    assert_eq!(status, 409, "{body}");

    // The token works on the token endpoint…
    let (status, body) = send(addr, &token, "手机记的一条");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"duplicate\":false"), "{body}");
    assert_eq!(seen.lock().unwrap().as_slice(), ["手机记的一条"]);
    assert!(server.status().last_write.is_some());

    // …and a fresh code can be issued for another phone.
    let status = server.new_pairing_code().expect("a new code");
    assert!(status.pairing_code.is_some());
    server.stop();
}

#[test]
fn a_missing_or_unknown_token_is_refused() {
    let (mut server, seen) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let (_, body) = pair(addr, &code);
    let token = token_of(&body);

    let origin = format!("http://{addr}");
    let (status, body) = request(
        addr,
        "POST",
        "/api/notes",
        &[
            ("Content-Type", "application/json"),
            ("Origin", origin.as_str()),
        ],
        "{\"text\":\"x\"}",
    );
    assert_eq!(status, 401, "{body}");
    assert!(body.contains("配对") || body.contains("pair"), "{body}");

    let (status, _) = send(addr, "00000000000000000000000000000000", "x");
    assert_eq!(status, 401);

    // A valid token is still accepted afterwards.
    let (status, _) = send(addr, &token, "ok");
    assert_eq!(status, 200);
    assert_eq!(seen.lock().unwrap().len(), 1);
    server.stop();
}

#[test]
fn a_token_that_stayed_idle_too_long_is_rejected() {
    let (mut server, seen) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let (_, body) = pair(addr, &code);
    let token = token_of(&body);

    age_tokens_for_tests(&server, TOKEN_IDLE_TTL + Duration::from_secs(1));
    let (status, body) = send(addr, &token, "太久了");
    assert_eq!(status, 401, "{body}");
    assert_eq!(server.status().devices, 0, "the idle token is dropped");
    assert!(seen.lock().unwrap().is_empty());
    server.stop();
}

#[test]
fn an_empty_note_is_refused() {
    let (mut server, seen) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let (_, body) = pair(addr, &code);
    let token = token_of(&body);

    let (status, body) = send(addr, &token, "   \n  ");
    assert_eq!(status, 400, "{body}");
    assert!(seen.lock().unwrap().is_empty());
    server.stop();
}

#[test]
fn a_body_or_note_over_the_limit_is_refused() {
    let (mut server, seen) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let (_, body) = pair(addr, &code);
    let token = token_of(&body);

    // Over the request-body cap: rejected by the transport layer.
    let oversized = "x".repeat(20 * 1024);
    let (status, _) = send(addr, &token, &oversized);
    assert_eq!(status, 413);

    // Inside the request cap but over the note cap: rejected by the handler.
    let long = "x".repeat(9 * 1024);
    let (status, body) = send(addr, &token, &long);
    assert_eq!(status, 413, "{body}");

    assert!(seen.lock().unwrap().is_empty(), "nothing was written");
    server.stop();
}

#[test]
fn pairing_attempts_are_rate_limited() {
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);

    for attempt in 0..5 {
        let (status, body) = pair(addr, "111111");
        assert_eq!(status, 403, "attempt {attempt}: {body}");
    }
    // The sixth try is refused even though the code would still be correct:
    // the limiter runs before the comparison.
    let (status, body) = pair(addr, &code);
    assert_eq!(status, 429, "{body}");
    assert_eq!(server.status().devices, 0);
    server.stop();
}

#[test]
fn writes_are_rate_limited() {
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let (_, body) = pair(addr, &code);
    let token = token_of(&body);

    for attempt in 0..20 {
        let (status, body) = send(addr, &token, &format!("第 {attempt} 条"));
        assert_eq!(status, 200, "attempt {attempt}: {body}");
    }
    let (status, body) = send(addr, &token, "再来一条");
    assert_eq!(status, 429, "{body}");
    server.stop();
}

#[test]
fn an_unknown_path_is_a_404() {
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let (status, body) = request(address(&server), "GET", "/nope", &[], "");
    assert_eq!(status, 404, "{body}");
    server.stop();
}

#[test]
fn cross_origin_write_is_rejected_before_rate_limit() {
    // V3：同网段恶意网页用 text/plain + 跨源 Origin POST /api/pair 必须 403，
    // 且不计入限流——随后正确的同源配对仍应成功（配额未被消耗）。
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let (status, _) = request(
        addr,
        "POST",
        "/api/pair",
        &[
            ("Content-Type", "text/plain"),
            ("Origin", "http://evil.example"),
        ],
        &format!("{{\"code\":\"{code}\"}}"),
    );
    assert_eq!(status, 403);
    let (status, _) = pair(addr, &code);
    assert_eq!(status, 200, "跨源尝试不应消耗限流配额");
    server.stop();
}

#[test]
fn wrong_host_write_is_rejected() {
    // V3：Host 不等于监听地址（DNS rebinding）即使 Origin 同源也拒绝。
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let origin = format!("http://{addr}");
    let (status, _) = request_with_host(
        addr,
        "rebound.example",
        "POST",
        "/api/pair",
        &[
            ("Content-Type", "application/json"),
            ("Origin", origin.as_str()),
        ],
        &format!("{{\"code\":\"{code}\"}}"),
    );
    assert_eq!(status, 403);
    let (status, _) = pair(addr, &code);
    assert_eq!(status, 200, "换回正确 Host 后应正常配对");
    server.stop();
}

#[test]
fn a_same_origin_write_without_json_content_type_is_rejected() {
    // V3：同源 + 正确 Host，但 Content-Type 是 text/plain——这是跨源页面无需预检
    // 就能发出的「简单请求」，必须 403，且不消耗限流配额。
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    let origin = format!("http://{addr}");
    let (status, _) = request(
        addr,
        "POST",
        "/api/pair",
        &[("Content-Type", "text/plain"), ("Origin", origin.as_str())],
        &format!("{{\"code\":\"{code}\"}}"),
    );
    assert_eq!(status, 403);
    let (status, body) = pair(addr, &code);
    assert_eq!(status, 200, "被拒的简单请求不应消耗限流配额：{body}");
    server.stop();
}

#[test]
fn pairing_code_expires_after_ttl_and_rotates() {
    // V8：过期配对码被拒，设置页自动轮换出的新码可用。
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    let code = current_code(&server);
    age_pairing_for_tests(&server, PAIRING_TTL + Duration::from_secs(1));
    let (status, body) = pair(addr, &code);
    assert_eq!(status, 403, "{body}");
    let rotated = current_code(&server);
    assert_ne!(rotated, code, "status 应自动轮换出新码");
    let (status, _) = pair(addr, &rotated);
    assert_eq!(status, 200);
    server.stop();
}

#[test]
fn stopping_the_server_releases_the_port() {
    let (mut server, _) = start(LOOPBACK_SUBNET);
    let addr = address(&server);
    assert_eq!(request(addr, "GET", "/", &[], "").0, 200);

    server.stop();

    // Nothing listens on that port any more: a connection is refused rather
    // than answered. (`stop` drops the runtime, which drops the listener.)
    let outcome = TcpStream::connect_timeout(&addr, Duration::from_secs(1));
    assert!(
        outcome.is_err(),
        "the port must be closed after stop, got a live socket"
    );
}

#[test]
fn a_taken_port_falls_back_to_an_ephemeral_one() {
    // The fixed port is only a convenience; the settings screen shows whatever
    // the server actually bound, so a busy port must not disable the feature.
    let blocker = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("blocker");
    let taken = blocker.local_addr().expect("blocker address");

    let (sink, _) = recording_sink();
    let mut server = start_for_tests(taken, LOOPBACK_SUBNET, sink).expect("falls back");
    assert_ne!(address(&server), taken);
    assert_eq!(request(address(&server), "GET", "/", &[], "").0, 200);
    server.stop();
}
