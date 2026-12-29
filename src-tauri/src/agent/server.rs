//! 回环 HTTP 服务：把「要密钥的 CLI」和「正在运行的拾笺」接起来。
//!
//! 威胁模型是**同机的另一个进程**，不是远端主机，所以：
//!
//! - 只绑 `127.0.0.1`，端口由系统分配，代理不会跑到局域网上去。
//! - 每个请求都要带 `Authorization: Bearer <token>`；令牌不匹配一律 401，
//!   响应里绝不回显令牌。
//! - 取用密钥前必须过 [`ApprovalGate`]：没人的点头，密钥就不出保险箱。
//!
//! 线程模型照抄局域网页面：一个专用线程 + 当前线程的 Tokio runtime。tokio
//! 没有 `process` feature（也没有 `rt-multi-thread`），所以子进程只能用
//! `std::process::Command` 同步跑——审批、解密、跑子进程这三段阻塞活整块
//! 丢进 `spawn_blocking`，runtime 的唯一线程才不会被占住。

use std::io::Read;
use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Serialize;
use serde_json::json;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::protocol::{
    AliasInfo, RunRequest, RunResponse, SecretRequest, is_valid_alias, is_valid_env_name,
};
use super::requests::PendingRequests;

/// 单条输出的上限。命令行工具的输出通常只有几 KB，但失控的脚本能刷出
/// 几百 MB；代理是给人用的，不是给日志用的，截断比撑爆内存好。
const MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// 请求体上限：里面只有别名、命令和环境变量名。
const MAX_BODY_BYTES: usize = 64 * 1024;

/// 代理能解密的凭据来源。由主代理用 Core 实现。
pub trait SecretSource: Send + Sync {
    /// 按别名解析出密钥明文。解析不到返回 Err（消息里**不得**含明文）。
    fn resolve(&self, alias: &str) -> Result<Zeroizing<String>, String>;
    /// 列出全部别名的元信息（**不含**任何值）。
    fn list(&self) -> Vec<AliasInfo>;
}

/// 人工审批闸门：每次取用密钥都要过它，由主代理接到界面上。
pub trait ApprovalGate: Send + Sync {
    /// 阻塞等待人工裁决。Ok(()) = 允许，Err(说明) = 拒绝或超时。
    fn approve(&self, alias: &str, env_name: &str) -> Result<(), String>;
}

/// 一个正在运行的代理。
///
/// 析构即停止：端口必须跟着拾笺的进程一起消失，不能在退出后还留着一个
/// 能取密钥的监听。
pub struct AgentServer {
    local: SocketAddr,
    shared: Arc<Shared>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    /// 访问令牌：只在内存里比对，任何时候都不回显、不入日志。
    token: String,
    source: Arc<dyn SecretSource>,
    gate: Arc<dyn ApprovalGate>,
    requests: Arc<PendingRequests>,
}

impl AgentServer {
    /// 绑定回环端口并开始服务。
    ///
    /// 返回前端口已经绑好：绑不上就报错，让设置界面告诉用户，而不是「显示
    /// 开着却没人监听」。端口由系统分配（绑 0 端口），主代理再把它写进
    /// [`super::endpoint_path`] 给 CLI 用。
    pub fn start(
        token: String,
        source: Arc<dyn SecretSource>,
        gate: Arc<dyn ApprovalGate>,
        requests: Arc<PendingRequests>,
    ) -> Result<AgentServer, String> {
        if token.trim().is_empty() {
            return Err(
                "代理令牌为空，拒绝启动 / the agent token is empty; refusing to start".into(),
            );
        }
        let shared = Arc::new(Shared {
            token,
            source,
            gate,
            requests,
        });
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<SocketAddr, String>>();
        let (stop_tx, stop_rx) = oneshot::channel();
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("agent-proxy".into())
            .spawn(move || serve(thread_shared, ready_tx, stop_rx))
            .map_err(|err| format!("启动代理线程失败 / cannot start the agent thread: {err}"))?;

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(local)) => Ok(AgentServer {
                local,
                shared,
                stop: Some(stop_tx),
                thread: Some(thread),
            }),
            Ok(Err(reason)) => {
                let _ = thread.join();
                Err(reason)
            }
            Err(_) => {
                let _ = stop_tx.send(());
                let _ = thread.join();
                Err("代理启动超时 / the agent proxy did not start in time".into())
            }
        }
    }

    /// 代理实际监听的端口。
    pub fn port(&self) -> u16 {
        self.local.port()
    }

    /// 代理实际监听的地址（永远是回环）。
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// 代理正在用的待处理请求登记表——界面往里填值用的就是它。
    pub fn requests(&self) -> &Arc<PendingRequests> {
        &self.shared.requests
    }

    /// 停止服务并等线程退出。
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for AgentServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 跑到 stop 通道响为止，然后返回，runtime（连同监听）随即被丢掉。
fn serve(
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
        // 只绑回环：代理的威胁模型是「同机的另一个进程」，绑到 0.0.0.0 等于
        // 把取密钥的入口开到局域网。
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(listener) => listener,
            Err(err) => {
                let _ = ready.send(Err(format!(
                    "无法监听 127.0.0.1：{err} / cannot listen on the loopback address"
                )));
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
        let app = router(shared).into_make_service();
        let _ = ready.send(Ok(local));
        let server = axum::serve(listener, app).into_future();
        tokio::pin!(server);
        // 把 server 丢在这里就立刻关掉监听；runtime 随后整个拆掉，正在跑的
        // 请求也随之取消。
        tokio::select! {
            _ = &mut server => {}
            _ = stop => {}
        }
    });
}

fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/v1/list", get(list))
        .route("/v1/run", post(run))
        .route("/v1/request", post(declare_request))
        .route("/v1/request/{id}", get(request_state))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            shared.clone(),
            require_token,
        ))
        .with_state(shared)
}

/// 每个请求都要过令牌这一关。
///
/// 401 的响应里不能说「令牌是 xxx」，也不回显它：回显等于把令牌抄进日志。
async fn require_token(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    if !authorized(&headers, &shared.token) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "访问令牌缺失或不正确 / Missing or invalid token",
        );
    }
    next.run(request).await
}

/// 头部里带的令牌对不对。
fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .map(|(scheme, value)| {
            scheme.eq_ignore_ascii_case("bearer") && constant_time_eq(value.trim(), token)
        })
        .unwrap_or(false)
}

/// 列出全部别名（只有元信息）。
async fn list(State(shared): State<Arc<Shared>>) -> Response {
    json_response(StatusCode::OK, json!({ "aliases": shared.source.list() }))
}

/// 用某条密钥跑一条命令。
async fn run(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    let Ok(request) = serde_json::from_slice::<RunRequest>(&body) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "请求格式不正确 / Malformed request",
        );
    };
    if request.command.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "命令为空 / The command is empty");
    }
    if !is_valid_env_name(&request.env_name) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "环境变量名不合法 / Invalid environment variable name",
        );
    }
    if !is_valid_alias(&request.alias) {
        return error_response(StatusCode::BAD_REQUEST, "别名不合法 / Invalid alias");
    }
    // 审批、解密、跑子进程都是阻塞活：整段丢进 blocking 线程池，runtime 的
    // 唯一线程才不会被占住（当前线程 runtime 上尤其重要）。
    let worker = shared.clone();
    let outcome = tokio::task::spawn_blocking(move || execute(worker, request)).await;
    match outcome {
        Ok(Ok(response)) => json_response(StatusCode::OK, response),
        Ok(Err((status, reason))) => error_response(status, &reason),
        Err(err) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("代理内部错误 / the agent proxy failed: {err}"),
        ),
    }
}

/// 一次完整的「取密钥并使用」。
///
/// 顺序是有讲究的：先问人（没有点头就不该去碰保险箱），再解密，最后才把
/// 明文交给子进程。
fn execute(shared: Arc<Shared>, request: RunRequest) -> Result<RunResponse, (StatusCode, String)> {
    // ① 人工审批：没有人的点头，密钥就不出保险箱。
    if let Err(reason) = shared.gate.approve(&request.alias, &request.env_name) {
        return Err((StatusCode::FORBIDDEN, reason));
    }
    // ② 解析密钥。解析失败就报错——错误消息里绝不能带明文。
    let secret = shared
        .source
        .resolve(&request.alias)
        .map_err(|reason| (StatusCode::UNPROCESSABLE_ENTITY, reason))?;
    // ③ 注入子进程环境并运行。
    let timeout = request.timeout_seconds.map(Duration::from_secs);
    match run_child(
        &request.command,
        request.cwd.as_deref(),
        &request.env_name,
        &secret,
        timeout,
    ) {
        Ok(outcome) => Ok(RunResponse {
            exit_code: outcome.exit_code,
            timed_out: outcome.timed_out,
            stdout: outcome.stdout,
            stderr: outcome.stderr,
        }),
        Err(reason) => Err((StatusCode::INTERNAL_SERVER_ERROR, reason)),
    }
}

/// 声明一条待录入的密钥。
async fn declare_request(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    let Ok(request) = serde_json::from_slice::<SecretRequest>(&body) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "请求格式不正确 / Malformed request",
        );
    };
    if !is_valid_alias(&request.alias) {
        return error_response(StatusCode::BAD_REQUEST, "别名不合法 / Invalid alias");
    }
    let id = shared
        .requests
        .declare(&request.alias, request.label.clone());
    json_response(StatusCode::OK, json!({ "requestId": id }))
}

/// 查一条请求现在的状态。
async fn request_state(State(shared): State<Arc<Shared>>, Path(id): Path<String>) -> Response {
    match shared.requests.status(&id) {
        Some(status) => json_response(
            StatusCode::OK,
            json!({ "state": status.state.as_str(), "alias": status.alias }),
        ),
        None => error_response(StatusCode::NOT_FOUND, "请求不存在 / Unknown request"),
    }
}

struct ChildOutcome {
    exit_code: Option<i32>,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

/// 跑一条命令，并把密钥作为环境变量注入。
///
/// 明文只在 [`Command::env`] 这一处交给操作系统；函数返回时 `Zeroizing`
/// 随即把它清零。（`Command` 自己那份拷贝会随 `spawn` 一起丢掉，操作系统
/// 那份在子进程退出前无法回收——这正是「用完即走」的意义。）
fn run_child(
    command: &[String],
    cwd: Option<&str>,
    env_name: &str,
    secret: &Zeroizing<String>,
    timeout: Option<Duration>,
) -> Result<ChildOutcome, String> {
    if secret.contains('\0') {
        // 内嵌 NUL 会让 Command::env 直接 panic；先挡下来，别让代理崩在栈上。
        return Err("密钥含有非法字符 / the secret contains an invalid character".into());
    }
    let mut child = Command::new(&command[0]);
    child.args(&command[1..]);
    if let Some(dir) = cwd {
        child.current_dir(dir);
    }
    // 唯一一处把明文交出去的地方。
    child.env(env_name, secret.as_str());
    child.stdin(Stdio::null());
    child.stdout(Stdio::piped());
    child.stderr(Stdio::piped());
    let mut child = child
        .spawn()
        .map_err(|err| format!("启动子进程失败 / cannot start the child process: {err}"))?;

    // 输出必须同时读：子进程写得比管道缓冲快时，不读就会互相等死。
    let stdout = child
        .stdout
        .take()
        .map(|pipe| spawn_reader(pipe, MAX_OUTPUT_BYTES));
    let stderr = child
        .stderr
        .take()
        .map(|pipe| spawn_reader(pipe, MAX_OUTPUT_BYTES));

    let deadline = timeout.map(|span| Instant::now() + span);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(err) => {
                return Err(format!(
                    "等待子进程失败 / cannot wait for the child process: {err}"
                ));
            }
        }
        if let Some(deadline) = deadline
            && Instant::now() >= deadline
        {
            // 超时就杀掉它：留一个还在跑的子进程等于把密钥留在外面。
            let _ = child.kill();
            timed_out = true;
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if timed_out {
        // 收尸，别留僵尸。
        let _ = child.wait();
    }
    let exit_code = status.and_then(|status| status.code());
    let (stdout_text, stdout_truncated) = join_reader(stdout);
    let (stderr_text, stderr_truncated) = join_reader(stderr);
    Ok(ChildOutcome {
        exit_code,
        timed_out,
        stdout: output_text(&stdout_text, stdout_truncated, secret),
        stderr: output_text(&stderr_text, stderr_truncated, secret),
    })
}

/// 读干一个管道，只留前 `limit` 字节。
///
/// 超出部分丢掉但**继续读**：停了读，子进程会卡在写管道上直到超时。
fn spawn_reader<R: Read + Send + 'static>(
    mut pipe: R,
    limit: usize,
) -> JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut kept: Vec<u8> = Vec::with_capacity(limit.min(8192));
        let mut chunk = [0u8; 8192];
        let mut truncated = false;
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if kept.len() < limit {
                        let room = limit - kept.len();
                        let take = room.min(count);
                        kept.extend_from_slice(&chunk[..take]);
                        if take < count {
                            truncated = true;
                        }
                    } else {
                        truncated = true;
                    }
                }
            }
        }
        (kept, truncated)
    })
}

/// 收读线程的结果。
fn join_reader(handle: Option<JoinHandle<(Vec<u8>, bool)>>) -> (Vec<u8>, bool) {
    match handle {
        Some(handle) => handle.join().unwrap_or_default(),
        None => (Vec::new(), false),
    }
}

/// 把读到的字节转成文本：超限就补上截断标记，并把可能出现的明文抹掉。
///
/// 子进程完全可能自己把环境变量打印出来（`echo $TOKEN`、崩溃报告里的环境
/// 快照）。代理的规矩是明文不进响应体，所以这里把输出里的明文换成占位符。
fn output_text(bytes: &[u8], truncated: bool, secret: &Zeroizing<String>) -> String {
    let decoded = String::from_utf8_lossy(bytes);
    let mut text = redact(&decoded, secret.as_str());
    if truncated {
        text.push_str(&truncation_marker());
    }
    text
}

/// 输出被截断时的标记——告诉调用方「这里不完整」，而不是让它以为看到了全部。
fn truncation_marker() -> String {
    format!(
        "\n…（输出已截断，上限 {MAX_OUTPUT_BYTES} 字节 / output truncated at {MAX_OUTPUT_BYTES} bytes）"
    )
}

/// 把文本里出现的明文换成占位符。
fn redact(text: &str, secret: &str) -> String {
    if secret.is_empty() || !text.contains(secret) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(secret) {
        out.push_str(&rest[..at]);
        out.push_str("[已隐去 / redacted]");
        rest = &rest[at + secret.len()..];
    }
    out.push_str(rest);
    out
}

fn json_response<T: Serialize>(status: StatusCode, value: T) -> Response {
    let mut response = (status, axum::Json(value)).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    headers.insert(
        header::HeaderName::from_static("x-content-type-options"),
        header::HeaderValue::from_static("nosniff"),
    );
    response
}

fn error_response(status: StatusCode, reason: &str) -> Response {
    json_response(status, json!({ "ok": false, "reason": reason }))
}

/// 比较两个秘密时不提前退出：比较耗时不随猜对的位数变化。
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_token_is_32_random_bytes_in_lower_case_hex() {
        let first = super::super::issue_token();
        let second = super::super::issue_token();
        assert_eq!(first.len(), 64, "32 bytes of hex");
        assert!(
            first
                .chars()
                .all(|char| char.is_ascii_digit() || ('a'..='f').contains(&char)),
            "the token must be lower-case hex"
        );
        assert_ne!(first, second, "two tokens must not repeat");
    }

    #[test]
    fn requests_without_a_matching_token_are_rejected() {
        let mut headers = HeaderMap::new();
        assert!(!authorized(&headers, "expected-token"));

        headers.insert(
            header::AUTHORIZATION,
            header::HeaderValue::from_static("Bearer wrong-token"),
        );
        assert!(!authorized(&headers, "expected-token"));

        headers.insert(
            header::AUTHORIZATION,
            header::HeaderValue::from_static("Bearer expected-token"),
        );
        assert!(authorized(&headers, "expected-token"));

        // 方案名大小写不敏感，令牌本身不能。
        headers.insert(
            header::AUTHORIZATION,
            header::HeaderValue::from_static("bearer expected-token"),
        );
        assert!(authorized(&headers, "expected-token"));
        headers.insert(
            header::AUTHORIZATION,
            header::HeaderValue::from_static("Bearer EXPECTED-TOKEN"),
        );
        assert!(!authorized(&headers, "expected-token"));
    }

    #[test]
    fn a_child_process_receives_the_secret_in_its_environment() {
        let command = if cfg!(windows) {
            vec![
                "cmd".to_string(),
                "/c".to_string(),
                "echo %SHIJIAN_AGENT_TEST_VAR%".to_string(),
            ]
        } else {
            vec![
                "sh".to_string(),
                "-c".to_string(),
                "echo $SHIJIAN_AGENT_TEST_VAR".to_string(),
            ]
        };
        let secret = Zeroizing::new("fixture-secret-value".to_string());
        let outcome = run_child(
            &command,
            None,
            "SHIJIAN_AGENT_TEST_VAR",
            &secret,
            Some(Duration::from_secs(30)),
        )
        .unwrap();
        assert_eq!(outcome.exit_code, Some(0));
        // 密钥确实到了子进程里（所以输出里本来会出现它）……
        assert!(!outcome.stdout.is_empty());
        // ……但它没有活着走出代理：响应体里看不到它。
        assert!(
            !outcome.stdout.contains("fixture-secret-value"),
            "the secret must not survive in the response"
        );
    }

    #[test]
    fn a_slow_child_is_killed_when_the_timeout_expires() {
        let command = if cfg!(windows) {
            vec![
                "ping".to_string(),
                "-n".to_string(),
                "6".to_string(),
                "127.0.0.1".to_string(),
            ]
        } else {
            vec!["sleep".to_string(), "5".to_string()]
        };
        let secret = Zeroizing::new("fixture-secret-value".to_string());
        let outcome = run_child(
            &command,
            None,
            "SHIJIAN_AGENT_TEST_VAR",
            &secret,
            Some(Duration::from_millis(300)),
        )
        .unwrap();
        assert!(outcome.timed_out, "the child must be reported as timed out");
        assert!(outcome.exit_code.is_none());
    }

    #[test]
    fn long_output_is_truncated_and_marked() {
        let secret = Zeroizing::new("fixture-secret-value".to_string());
        let bytes = vec![b'a'; 32];
        assert_eq!(output_text(&bytes, false, &secret), "a".repeat(32));
        let marked = output_text(&bytes, true, &secret);
        assert!(marked.contains("截断"), "{marked}");
    }

    #[test]
    fn the_secret_never_survives_in_the_captured_output() {
        let secret = Zeroizing::new("fixture-secret-value".to_string());
        let text = "before fixture-secret-value after fixture-secret-value";
        let redacted = redact(text, secret.as_str());
        assert!(!redacted.contains("fixture-secret-value"));
        assert!(redacted.contains("before"));
        assert!(redacted.contains("after"));
        assert!(redacted.contains("已隐去"));
    }

    #[test]
    fn an_empty_secret_changes_nothing() {
        let secret = Zeroizing::new(String::new());
        assert_eq!(redact("plain output", secret.as_str()), "plain output");
    }
}
