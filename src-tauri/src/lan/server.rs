//! The LAN capture server.
//!
//! One router, one dedicated thread, one socket. The thread owns a
//! current-thread Tokio runtime so the rest of the app never has to know about
//! async: `LanServer::start` blocks until the socket is bound (so a failure is
//! reported to the settings screen instead of silently not listening), and
//! `LanServer::stop` drops the whole runtime, which closes the listener — that
//! is what makes "关闭即释放端口" observable rather than a matter of timing.
//!
//! Every request is checked against the local subnet in middleware before any
//! body is read, and the write endpoint additionally requires a session token
//! issued by a one-time pairing code.

use std::collections::HashMap;
use std::future::IntoFuture;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::oneshot;

use super::LanStatus;
use super::addr::{self, LanInterface};
use super::page::MOBILE_PAGE;
use crate::core::LanCapture;
use crate::core::time::rfc3339_from_system_time;

/// Convenience port. If it is taken the server falls back to an ephemeral one;
/// the settings screen always shows the address that is actually listening.
const DEFAULT_PORT: u16 = 17_600;

/// Largest request body accepted, JSON wrapper included.
const MAX_BODY_BYTES: usize = 16 * 1024;
/// Largest note text accepted. Cards are summaries; a sticky note that needs
/// more than this is not being written on a phone keyboard.
pub const MAX_NOTE_BYTES: usize = 8 * 1024;

/// How long a session token survives without being used.
pub(super) const TOKEN_IDLE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Hard ceiling on a session token's lifetime, regardless of use: a leaked
/// token must not stay valid forever simply because it is used once a day.
pub(super) const TOKEN_ABSOLUTE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// An unused pairing code expires after this long; the settings screen auto-
/// rotates to a fresh one, so a shoulder-surfed or leaked code cannot be tried
/// indefinitely by a slow brute-force (V8).
pub(super) const PAIRING_TTL: Duration = Duration::from_secs(5 * 60);

/// Pairing attempts allowed per source address, and in total.
const PAIR_WINDOW: Duration = Duration::from_secs(10 * 60);
const PAIR_MAX_PER_PEER: u32 = 5;
const PAIR_MAX_TOTAL: u32 = 20;
/// Wrong guesses allowed against ONE pairing code before it is invalidated and
/// the desktop has to generate a new one.
const PAIR_MAX_FAILURES_PER_CODE: u32 = 3;

/// Note writes allowed per source address.
const NOTE_WINDOW: Duration = Duration::from_secs(60);
const NOTE_MAX_PER_PEER: u32 = 20;

/// Writes one note. Boxed so the network layer has no opinion about storage:
/// production code delegates to `Core::import_lan_capture`, tests record the
/// text.
pub type NoteSink = Arc<dyn Fn(&str) -> Result<LanCapture, String> + Send + Sync>;

/// A running LAN page.
///
/// Dropping it without calling [`LanServer::stop`] leaks the thread and keeps
/// the port bound, so every owner keeps it inside an `Option` and stops it
/// explicitly (disable, quit, data-directory switch).
pub struct LanServer {
    local: SocketAddr,
    shared: Arc<Shared>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    interface: LanInterface,
    sink: NoteSink,
    /// The address the listener actually bound (port may differ from the
    /// preferred one). Set once after `bind`, read by the origin guard to
    /// reject DNS-rebinding and cross-origin writes (V3).
    local: std::sync::OnceLock<SocketAddr>,
    inner: Mutex<Inner>,
}

struct Inner {
    /// The one-time code; `None` once a device used it.
    pairing: Option<String>,
    /// When the current pairing code expires; `None` mirrors `pairing`.
    pairing_expires: Option<Instant>,
    /// Wrong guesses against the current code (reset on rotation/new code).
    pairing_failures: u32,
    tokens: Vec<SessionToken>,
    last_write: Option<SystemTime>,
    pair_attempts: HashMap<Ipv4Addr, Window>,
    pair_total: Window,
    note_attempts: HashMap<Ipv4Addr, Window>,
}

impl Inner {
    fn new(pairing: String) -> Self {
        let now = Instant::now();
        Self {
            pairing: Some(pairing),
            pairing_expires: Some(now + PAIRING_TTL),
            pairing_failures: 0,
            tokens: Vec::new(),
            last_write: None,
            pair_attempts: HashMap::new(),
            pair_total: Window::fresh(now),
            note_attempts: HashMap::new(),
        }
    }

    /// Drops tokens that went unused for [`TOKEN_IDLE_TTL`].
    fn prune(&mut self, now: Instant) {
        self.tokens.retain(|token| {
            now.saturating_duration_since(token.last_used) <= TOKEN_IDLE_TTL
                && now.saturating_duration_since(token.issued_at) <= TOKEN_ABSOLUTE_TTL
        });
    }

    /// Refresh the pairing code when the current one has expired, so the code
    /// the settings screen shows is always fresh — auto-rotation (V8). A code
    /// that was already spent (`pairing == None`) is left alone.
    fn ensure_pairing_fresh(&mut self, now: Instant) {
        let expired = self
            .pairing_expires
            .map(|t| now.saturating_duration_since(t) > Duration::ZERO)
            .unwrap_or(false);
        if self.pairing.is_some()
            && expired
            && let Ok(code) = random_code()
        {
            self.pairing = Some(code);
            self.pairing_expires = Some(now + PAIRING_TTL);
            self.pairing_failures = 0;
        }
    }
}

struct SessionToken {
    value: String,
    last_used: Instant,
    issued_at: Instant,
}

/// Sliding-window counter: records the timestamps of recent attempts and only
/// counts those still inside the window. Unlike a fixed window it cannot be
/// burst at the boundary, so a slow brute-force cannot dump a full quota the
/// instant a window rolls over (V8).
#[derive(Clone)]
struct Window {
    events: Vec<Instant>,
}

impl Window {
    fn fresh(_now: Instant) -> Self {
        Self { events: Vec::new() }
    }

    fn allow(&mut self, now: Instant, span: Duration, max: u32) -> bool {
        self.events
            .retain(|t| now.saturating_duration_since(*t) <= span);
        if self.events.len() as u32 >= max {
            return false;
        }
        self.events.push(now);
        true
    }
}

impl LanServer {
    /// Binds the page to `interface` and starts accepting requests.
    pub fn start(interface: LanInterface, sink: NoteSink) -> Result<LanServer, String> {
        if !addr::is_lan_ipv4(interface.ip) {
            return Err(format!(
                "{} 不是局域网 IPv4 地址 / not a LAN address",
                interface.ip
            ));
        }
        Self::spawn(
            SocketAddr::new(IpAddr::V4(interface.ip), DEFAULT_PORT),
            interface,
            sink,
        )
    }

    fn spawn(
        preferred: SocketAddr,
        interface: LanInterface,
        sink: NoteSink,
    ) -> Result<LanServer, String> {
        let pairing = random_code()?;
        let shared = Arc::new(Shared {
            interface,
            sink,
            local: std::sync::OnceLock::new(),
            inner: Mutex::new(Inner::new(pairing)),
        });
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<SocketAddr, String>>();
        let (stop_tx, stop_rx) = oneshot::channel();
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("lan-capture".into())
            .spawn(move || serve(preferred, thread_shared, ready_tx, stop_rx))
            .map_err(|err| format!("启动局域网页面失败 / cannot start the LAN thread: {err}"))?;

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(local)) => {
                eprintln!(
                    "手机捕获已开启：http://{local}/（网段 {}）",
                    interface.subnet_label()
                );
                Ok(LanServer {
                    local,
                    shared,
                    stop: Some(stop_tx),
                    thread: Some(thread),
                })
            }
            Ok(Err(reason)) => {
                let _ = thread.join();
                Err(reason)
            }
            Err(_) => {
                let _ = stop_tx.send(());
                let _ = thread.join();
                Err("局域网页面启动超时 / the LAN page did not start in time".into())
            }
        }
    }

    /// Current address, one-time code and counters for the settings screen.
    pub fn status(&self) -> LanStatus {
        let now = Instant::now();
        let mut inner = crate::lock(&self.shared.inner);
        inner.prune(now);
        // 展示前刷新过期配对码：用户在设置页看到的始终是一个可用的新码（V8 自动轮换）。
        inner.ensure_pairing_fresh(now);
        LanStatus {
            enabled: true,
            address: self.local.to_string(),
            url: format!("http://{}/", self.local),
            pairing_code: inner.pairing.clone(),
            devices: inner.tokens.len(),
            last_write: inner.last_write.map(rfc3339_from_system_time),
        }
    }

    /// Replaces the code. Existing devices keep their tokens: regenerating is
    /// how a second phone is paired, not how the first one is kicked out.
    pub fn new_pairing_code(&self) -> Result<LanStatus, String> {
        let code = random_code()?;
        let now = Instant::now();
        {
            let mut inner = crate::lock(&self.shared.inner);
            inner.pairing = Some(code);
            inner.pairing_expires = Some(now + PAIRING_TTL);
            inner.pairing_failures = 0;
        }
        Ok(self.status())
    }

    /// Kicks every paired device out. The caller (settings screen) uses this
    /// when the user suspects a device/token leaked; the pairing code is kept.
    pub fn revoke_all_sessions(&self) -> LanStatus {
        {
            let mut inner = crate::lock(&self.shared.inner);
            inner.tokens.clear();
        }
        self.status()
    }

    /// Stops accepting, closes the socket and waits for the thread to finish.
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for LanServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Binds `preferred`, falling back to an ephemeral port when it is taken.
async fn bind(preferred: SocketAddr) -> Result<tokio::net::TcpListener, String> {
    match tokio::net::TcpListener::bind(preferred).await {
        Ok(listener) => Ok(listener),
        Err(err) if preferred.port() != 0 => {
            let fallback = SocketAddr::new(preferred.ip(), 0);
            tokio::net::TcpListener::bind(fallback)
                .await
                .map_err(|_| format!("无法监听 {}：{err} / cannot listen", preferred.ip()))
        }
        Err(err) => Err(format!(
            "无法监听 {}：{err} / cannot listen",
            preferred.ip()
        )),
    }
}

/// Runs the server until the stop channel fires, then returns so the runtime
/// (and with it the listener) is dropped.
fn serve(
    preferred: SocketAddr,
    shared: Arc<Shared>,
    ready: std::sync::mpsc::Sender<Result<SocketAddr, String>>,
    stop: oneshot::Receiver<()>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            let _ = ready.send(Err(format!(
                "创建网络运行时失败 / cannot create the network runtime: {err}"
            )));
            return;
        }
    };
    runtime.block_on(async move {
        let listener = match bind(preferred).await {
            Ok(listener) => listener,
            Err(reason) => {
                let _ = ready.send(Err(reason));
                return;
            }
        };
        let local = match listener.local_addr() {
            Ok(local) => local,
            Err(err) => {
                let _ = ready.send(Err(format!(
                    "读取监听地址失败 / cannot read the listening address: {err}"
                )));
                return;
            }
        };
        // 记录实际监听地址，供 V3 的 Host/Origin 校验使用（端口可能因回退而异）。
        let _ = shared.local.set(local);
        let app = router(shared).into_make_service_with_connect_info::<SocketAddr>();
        let _ = ready.send(Ok(local));
        let server = axum::serve(listener, app).into_future();
        tokio::pin!(server);
        // Dropping `server` here closes the listener immediately; the runtime is
        // torn down right after, which cancels any request still in flight.
        tokio::select! {
            _ = &mut server => {}
            _ = stop => {}
        }
    });
}

fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/api/pair", post(pair))
        .route("/api/notes", post(capture))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(shared.clone(), same_network))
        .with_state(shared)
}

/// Rejects anything that did not come from the page's own subnet.
///
/// Runs before routing and before the body is read, so an outside device cannot
/// make the app allocate a body or reach a handler at all.
async fn same_network(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let IpAddr::V4(peer_ip) = peer.ip() else {
        return error_response(
            StatusCode::FORBIDDEN,
            "只接受局域网 IPv4 请求 / IPv4 on the local network only",
        );
    };
    if !addr::same_subnet(peer_ip, shared.interface.ip, shared.interface.prefix_len) {
        return error_response(
            StatusCode::FORBIDDEN,
            "来源地址不在同一网段 / Client is outside the local network",
        );
    }
    next.run(request).await
}

/// V3：写请求（pair / capture）必须满足三条，否则 403：
/// 1. `Host` 等于实际监听地址（含端口）——阻止 DNS rebinding 读取响应；
/// 2. `Origin` 缺失或与监听地址同源——阻止同网段恶意网页跨源 POST；
/// 3. `Content-Type` 为 `application/json`——`text/plain` 跨源简单请求不会触发
///    预检，借此挡掉不发预检的跨源写入。
fn same_origin_write(shared: &Shared, headers: &HeaderMap) -> bool {
    let Some(local) = shared.local.get() else {
        return false;
    };
    let host_ok = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| h == local.to_string())
        .unwrap_or(false);
    if !host_ok {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && !origin_equals(origin, *local)
    {
        return false;
    }
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| {
            ct.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false)
}

/// True when `origin`'s authority (host[:port]) matches the listening address.
fn origin_equals(origin: &str, local: SocketAddr) -> bool {
    let authority = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .unwrap_or(origin);
    let authority = authority.split('/').next().unwrap_or(authority);
    authority == local.to_string()
}

async fn page() -> Response {
    let mut response = Html(MOBILE_PAGE).into_response();
    let headers = response.headers_mut();
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; \
             connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairBody {
    code: String,
}

async fn pair(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // V3：跨源 / Host 不匹配 / 非 JSON 的写请求一律拒绝，且不计入限流（不让
    // 同网段恶意网页消耗合法手机的尝试次数）。
    if !same_origin_write(&shared, &headers) {
        return error_response(
            StatusCode::FORBIDDEN,
            "请求来源不被允许 / request origin not allowed",
        );
    }
    let Ok(payload) = serde_json::from_slice::<PairBody>(&body) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "请求格式不正确 / Malformed request",
        );
    };
    let IpAddr::V4(peer) = peer.ip() else {
        return error_response(StatusCode::FORBIDDEN, "来源地址无法识别 / Unknown client");
    };
    let now = Instant::now();
    let mut inner = crate::lock(&shared.inner);
    if !allow(
        &mut inner.pair_attempts,
        peer,
        now,
        PAIR_WINDOW,
        PAIR_MAX_PER_PEER,
    ) || !inner.pair_total.allow(now, PAIR_WINDOW, PAIR_MAX_TOTAL)
    {
        return error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "尝试次数过多，请稍后再试 / Too many attempts; wait a moment",
        );
    }
    let Some(expected) = inner.pairing.clone() else {
        if inner.pairing_failures >= PAIR_MAX_FAILURES_PER_CODE {
            return error_response(
                StatusCode::FORBIDDEN,
                "配对码错误次数过多，已失效；请在桌面端重新生成 / Too many wrong attempts; generate a new code on the desktop",
            );
        }
        return error_response(
            StatusCode::CONFLICT,
            "配对码已被使用，请在桌面端生成新的 / This code was already used; generate a new one on the desktop",
        );
    };
    // V8：过期配对码直接拒绝。这次尝试已计入上面的限流，慢速爆破无法靠等 TTL
    // 续命；随后刷新展示码，让设置页给出一个可用的新码。
    let expired = inner
        .pairing_expires
        .map(|t| now.saturating_duration_since(t) > Duration::ZERO)
        .unwrap_or(false);
    if expired {
        inner.ensure_pairing_fresh(now);
        return error_response(
            StatusCode::FORBIDDEN,
            "配对码已过期，请在桌面端生成新的 / pairing code expired; generate a new one on the desktop",
        );
    }
    if !constant_time_eq(payload.code.trim(), &expected) {
        inner.pairing_failures = inner.pairing_failures.saturating_add(1);
        if inner.pairing_failures >= PAIR_MAX_FAILURES_PER_CODE {
            inner.pairing = None;
            inner.pairing_expires = None;
            return error_response(
                StatusCode::FORBIDDEN,
                "配对码错误次数过多，已失效；请在桌面端重新生成 / Too many wrong attempts; generate a new code on the desktop",
            );
        }
        return error_response(StatusCode::FORBIDDEN, "配对码不正确 / Wrong pairing code");
    }
    let token = match random_token() {
        Ok(token) => token,
        Err(reason) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, &reason),
    };
    // One-time: the code cannot pair a second device.
    inner.pairing = None;
    inner.tokens.push(SessionToken {
        value: token.clone(),
        last_used: now,
        issued_at: now,
    });
    json_response(StatusCode::OK, json!({ "ok": true, "token": token }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoteBody {
    text: String,
}

async fn capture(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // V3：与 pair 同一道同源闸门，阻止跨源网页写入便签。
    if !same_origin_write(&shared, &headers) {
        return error_response(
            StatusCode::FORBIDDEN,
            "请求来源不被允许 / request origin not allowed",
        );
    }
    let IpAddr::V4(peer) = peer.ip() else {
        return error_response(StatusCode::FORBIDDEN, "来源地址无法识别 / Unknown client");
    };
    let now = Instant::now();
    {
        let mut inner = crate::lock(&shared.inner);
        if !authorized(&mut inner, &headers, now) {
            return error_response(
                StatusCode::UNAUTHORIZED,
                "会话已失效，请重新配对 / Session expired; pair again",
            );
        }
        if !allow(
            &mut inner.note_attempts,
            peer,
            now,
            NOTE_WINDOW,
            NOTE_MAX_PER_PEER,
        ) {
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                "发送太频繁，请稍后再试 / Too many notes; slow down",
            );
        }
    }
    let Ok(payload) = serde_json::from_slice::<NoteBody>(&body) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "请求格式不正确 / Malformed request",
        );
    };
    if payload.text.trim().is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "正文为空 / Empty note");
    }
    if payload.text.len() > MAX_NOTE_BYTES {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!("正文过长，上限 {MAX_NOTE_BYTES} 字节 / note too long"),
        );
    }

    // Writing a note touches the filesystem, the index and the vault-aware
    // core lock; it must not run on the network thread.
    let sink = shared.sink.clone();
    let text = payload.text;
    let outcome = tokio::task::spawn_blocking(move || sink(&text)).await;
    match outcome {
        Ok(Ok(LanCapture::Created { rel_path })) => {
            crate::lock(&shared.inner).last_write = Some(SystemTime::now());
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "duplicate": false, "note": rel_path }),
            )
        }
        Ok(Ok(LanCapture::Duplicate { rel_path })) => json_response(
            StatusCode::OK,
            json!({ "ok": true, "duplicate": true, "note": rel_path }),
        ),
        // Rejections (key material, encryption claims, unreadable inbox) are
        // shown to the phone as-is: the point of the check is that the user
        // learns why, not that the request quietly disappears.
        Ok(Err(reason)) => json_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "ok": false, "reason": reason }),
        ),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("写入失败 / write failed: {err}"),
        ),
    }
}

fn allow(
    map: &mut HashMap<Ipv4Addr, Window>,
    peer: Ipv4Addr,
    now: Instant,
    span: Duration,
    max: u32,
) -> bool {
    // Bound the map: a subnet full of short-lived addresses must not grow it
    // without limit. Drop windows whose every event already left the span.
    if map.len() > 256 {
        map.retain(|_, window| {
            window
                .events
                .iter()
                .any(|t| now.saturating_duration_since(*t) <= span)
        });
    }
    map.entry(peer)
        .or_insert_with(|| Window::fresh(now))
        .allow(now, span, max)
}

fn authorized(inner: &mut Inner, headers: &HeaderMap, now: Instant) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return false;
    }
    let token = token.trim();
    if token.is_empty() {
        return false;
    }
    inner.prune(now);
    match inner
        .tokens
        .iter_mut()
        .find(|entry| constant_time_eq(&entry.value, token))
    {
        Some(entry) => {
            entry.last_used = now;
            true
        }
        None => false,
    }
}

fn json_response(status: StatusCode, value: serde_json::Value) -> Response {
    let mut response = (status, axum::Json(value)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn error_response(status: StatusCode, reason: &str) -> Response {
    json_response(status, json!({ "ok": false, "reason": reason }))
}

/// Compares two secrets without an early exit, so the comparison time does not
/// shorten a guess at the pairing code or a token.
fn constant_time_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}

/// 12 Crockford-style characters (A-Z without I/L/O + 2-9) drawn from the OS
/// random source: about 59.5 bits, grouped visually in the page. A six-digit
/// numeric code was guessable over a long-lived LAN exposure; even with rate
/// limiting, a much larger space plus per-code invalidation removes that
/// window.
fn random_code() -> Result<String, String> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    const LEN: usize = 12;
    let mut out = String::with_capacity(LEN);
    while out.len() < LEN {
        for byte in random_bytes::<32>()? {
            // 248 = 31 * 8: reject the biased tail so every character is uniform.
            if byte < 248 && out.len() < LEN {
                out.push(ALPHABET[(byte % ALPHABET.len() as u8) as usize] as char);
            }
        }
    }
    Ok(out)
}

/// A 256-bit session token as lowercase hex.
fn random_token() -> Result<String, String> {
    let bytes = random_bytes::<32>()?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut buffer = [0u8; N];
    getrandom::fill(&mut buffer)
        .map_err(|err| format!("系统随机数不可用 / no system randomness: {err}"))?;
    Ok(buffer)
}

#[cfg(test)]
pub(super) fn start_for_tests(
    bind: SocketAddr,
    interface: LanInterface,
    sink: NoteSink,
) -> Result<LanServer, String> {
    LanServer::spawn(bind, interface, sink)
}

/// Backdates every issued token, so the idle-expiry rule can be tested without
/// waiting a day.
#[cfg(test)]
pub(super) fn age_tokens_for_tests(server: &LanServer, age: Duration) {
    let now = Instant::now();
    let mut inner = crate::lock(&server.shared.inner);
    for token in &mut inner.tokens {
        token.last_used = now.checked_sub(age).unwrap_or(now);
        token.issued_at = now.checked_sub(age).unwrap_or(now);
    }
}

/// Backdates the pairing code's expiry, so the TTL rule can be tested without
/// waiting five minutes (V8).
#[cfg(test)]
pub(super) fn age_pairing_for_tests(server: &LanServer, age: Duration) {
    let now = Instant::now();
    let mut inner = crate::lock(&server.shared.inner);
    if let Some(t) = inner.pairing_expires.as_mut() {
        *t = now.checked_sub(age).unwrap_or(now);
    }
}
