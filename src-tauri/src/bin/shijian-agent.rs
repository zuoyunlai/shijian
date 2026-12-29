//! `shijian-agent`：拾笺凭据代理的命令行客户端。
//!
//! 它只做四件事：列出别名、把命令交给代理跑（代理把密钥注入子进程的环境
//! 变量）、声明一条待录入的密钥、查这条请求的状态。
//!
//! 客户端**永远拿不到密钥明文**：密钥只进子进程的环境，不进这里的 stdout，
//! 也不进任何响应体。想用密钥，就得先在拾笺的界面里被人点头一次。
//!
//! 端口与令牌从拾笺的配置目录读（见 `agent::token_path` /
//! `agent::endpoint_path`）；读不到就明确报错，让用户去设置里开代理，而不是
//! 静默失败。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use shijian_lib::agent;

const USAGE: &str = "\
用法 / Usage:
  shijian-agent list
  shijian-agent run --alias <别名> --env <环境变量名> [--cwd <目录>] [--timeout <秒>] -- <命令> [参数...]
  shijian-agent request --alias <别名> [--label <说明>]
  shijian-agent request-wait <请求 id> [--timeout <秒>]
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(code) => std::process::exit(code),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    }
}

fn dispatch(args: &[String]) -> Result<i32, String> {
    let Some(subcommand) = args.first() else {
        print!("{USAGE}");
        return Ok(2);
    };
    match subcommand.as_str() {
        "list" => cmd_list(),
        "run" => cmd_run(&args[1..]),
        "request" => cmd_request(&args[1..]),
        "request-wait" => cmd_request_wait(&args[1..]),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => Err(format!(
            "未知子命令 {other} / unknown subcommand {other}\n{USAGE}"
        )),
    }
}

/// 代理的端口与令牌。
struct Endpoint {
    port: u16,
    token: String,
}

/// 读端口与令牌。
///
/// 两份文件都读不到就明确报错：代理没开、或者拾笺没在跑，用户得知道。
fn load_endpoint() -> Result<Endpoint, String> {
    let token_path = agent::token_path();
    let token = std::fs::read_to_string(&token_path).map_err(|_| {
        format!(
            "读不到代理令牌（{}）：请先在拾笺的设置里开启「Agent 凭据代理」 / cannot read the agent token; turn on the agent proxy in Shijian first",
            token_path.display()
        )
    })?;
    let token = token.trim().to_owned();
    if token.is_empty() {
        return Err(format!(
            "代理令牌是空的（{}）：请先在拾笺的设置里开启「Agent 凭据代理」 / the agent token is empty; turn on the agent proxy in Shijian first",
            token_path.display()
        ));
    }
    let endpoint_path = agent::endpoint_path();
    let raw = std::fs::read_to_string(&endpoint_path).map_err(|_| {
        format!(
            "读不到代理端口（{}）：请先在拾笺的设置里开启「Agent 凭据代理」 / cannot read the agent endpoint; turn on the agent proxy in Shijian first",
            endpoint_path.display()
        )
    })?;
    let json: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
        format!(
            "代理端口文件读不出来（{}）/ cannot parse the agent endpoint file",
            endpoint_path.display()
        )
    })?;
    let port = json
        .get("port")
        .and_then(|value| value.as_u64())
        .and_then(|port| u16::try_from(port).ok())
        .ok_or_else(|| {
            format!(
                "代理端口文件里没有端口（{}）/ the agent endpoint file carries no port",
                endpoint_path.display()
            )
        })?;
    Ok(Endpoint { port, token })
}

/// 列出全部别名。
fn cmd_list() -> Result<i32, String> {
    let endpoint = load_endpoint()?;
    let (status, body) = http(
        &endpoint,
        "GET",
        "/v1/list",
        None,
        Some(Duration::from_secs(30)),
    )?;
    if status != 200 {
        return Err(describe_failure(status, &body));
    }
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|err| {
        format!("代理返回的别名列表无法解析 / cannot parse the alias list: {err}")
    })?;
    let aliases = json
        .get("aliases")
        .and_then(|value| value.as_array())
        .ok_or("代理返回的别名列表格式不对 / the alias list has an unexpected shape")?;
    for item in aliases {
        let alias = item
            .get("alias")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let updated = item
            .get("updated")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let tags = item
            .get("tags")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|tag| tag.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        println!("{alias}\t{updated}\t{tags}");
    }
    Ok(0)
}

/// 跑一条命令：密钥由代理注入子进程的环境。
fn cmd_run(args: &[String]) -> Result<i32, String> {
    let mut alias: Option<String> = None;
    let mut env: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut timeout: Option<u64> = None;
    let mut command: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--alias" => {
                alias = args.get(index + 1).cloned();
                index += 2;
            }
            "--env" => {
                env = args.get(index + 1).cloned();
                index += 2;
            }
            "--cwd" => {
                cwd = args.get(index + 1).cloned();
                index += 2;
            }
            "--timeout" => {
                timeout = args
                    .get(index + 1)
                    .and_then(|value| value.parse::<u64>().ok());
                index += 2;
            }
            "--" => {
                command = args[index + 1..].to_vec();
                break;
            }
            other if other.starts_with("--") => {
                return Err(format!(
                    "未知参数 {other} / unknown argument {other}\n{USAGE}"
                ));
            }
            // 第一个非选项参数开始就是命令，它后面的都算命令的一部分。
            _ => {
                command = args[index..].to_vec();
                break;
            }
        }
    }
    let alias = alias.ok_or_else(|| format!("--alias 不能为空\n{USAGE}"))?;
    let env = env.ok_or_else(|| format!("--env 不能为空\n{USAGE}"))?;
    if command.is_empty() {
        return Err(format!("没有要执行的命令 / no command to run\n{USAGE}"));
    }
    let endpoint = load_endpoint()?;
    let body = serde_json::json!({
        "alias": alias,
        "envName": env,
        "command": command,
        "cwd": cwd,
        "timeoutSeconds": timeout,
    });
    let payload = serde_json::to_string(&body)
        .map_err(|err| format!("请求序列化失败 / cannot serialize the request: {err}"))?;
    // 子进程可能跑很久，所以这里不设读超时：连接失败会立刻报错，跑得久是
    // 用户自己的命令。
    let (status, text) = http(&endpoint, "POST", "/v1/run", Some(&payload), None)?;
    if status != 200 {
        return Err(describe_failure(status, &text));
    }
    let json: serde_json::Value = serde_json::from_str(&text)
        .map_err(|err| format!("代理返回的结果无法解析 / cannot parse the run result: {err}"))?;
    let stdout = json
        .get("stdout")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let stderr = json
        .get("stderr")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    print_stream(stdout);
    eprint_stream(stderr);
    let timed_out = json
        .get("timedOut")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if timed_out {
        eprintln!("子进程超时，已被终止 / the child process timed out and was killed");
        return Ok(124);
    }
    let code = json
        .get("exitCode")
        .and_then(|value| value.as_i64())
        .unwrap_or(1);
    Ok(code.clamp(0, 255) as i32)
}

/// 声明一条待录入的密钥。
fn cmd_request(args: &[String]) -> Result<i32, String> {
    let mut alias: Option<String> = None;
    let mut label: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--alias" => {
                alias = args.get(index + 1).cloned();
                index += 2;
            }
            "--label" => {
                label = args.get(index + 1).cloned();
                index += 2;
            }
            other => {
                return Err(format!(
                    "未知参数 {other} / unknown argument {other}\n{USAGE}"
                ));
            }
        }
    }
    let alias = alias.ok_or_else(|| format!("--alias 不能为空\n{USAGE}"))?;
    let endpoint = load_endpoint()?;
    let body = serde_json::json!({ "alias": alias, "label": label });
    let payload = serde_json::to_string(&body)
        .map_err(|err| format!("请求序列化失败 / cannot serialize the request: {err}"))?;
    let (status, text) = http(
        &endpoint,
        "POST",
        "/v1/request",
        Some(&payload),
        Some(Duration::from_secs(30)),
    )?;
    if status != 200 {
        return Err(describe_failure(status, &text));
    }
    let json: serde_json::Value = serde_json::from_str(&text)
        .map_err(|err| format!("代理返回的结果无法解析 / cannot parse the response: {err}"))?;
    let id = json
        .get("requestId")
        .and_then(|value| value.as_str())
        .ok_or("代理没有返回请求 id / the proxy did not return a request id")?;
    println!("{id}");
    Ok(0)
}

/// 轮询一条请求，直到它不再是 pending。
fn cmd_request_wait(args: &[String]) -> Result<i32, String> {
    let mut id: Option<String> = None;
    let mut timeout: u64 = 300;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--timeout" => {
                timeout = args
                    .get(index + 1)
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(300);
                index += 2;
            }
            other if other.starts_with("--") => {
                return Err(format!(
                    "未知参数 {other} / unknown argument {other}\n{USAGE}"
                ));
            }
            other => {
                id = Some(other.to_owned());
                index += 1;
            }
        }
    }
    let id = id.ok_or_else(|| format!("要等待的请求 id 不能为空\n{USAGE}"))?;
    // id 会进 URL 路径，挡掉不该出现的东西。
    if !id
        .chars()
        .all(|char| char.is_ascii_alphanumeric() || char == '-' || char == '_')
    {
        return Err("请求 id 含有非法字符 / the request id has invalid characters".into());
    }
    let endpoint = load_endpoint()?;
    let deadline = Instant::now() + Duration::from_secs(timeout);
    loop {
        let (status, text) = http(
            &endpoint,
            "GET",
            &format!("/v1/request/{id}"),
            None,
            Some(Duration::from_secs(30)),
        )?;
        if status == 404 {
            return Err("请求不存在 / unknown request".into());
        }
        if status != 200 {
            return Err(describe_failure(status, &text));
        }
        let json: serde_json::Value = serde_json::from_str(&text)
            .map_err(|err| format!("代理返回的结果无法解析 / cannot parse the response: {err}"))?;
        let state = json
            .get("state")
            .and_then(|value| value.as_str())
            .unwrap_or("pending");
        if state != "pending" {
            println!("{state}");
            return Ok(if state == "fulfilled" { 0 } else { 1 });
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "等了 {timeout} 秒，请求还是 pending / timed out waiting for the request"
            ));
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// 把一段输出写到 stdout，末尾补一个换行（免得下一条提示粘上来）。
fn print_stream(text: &str) {
    if text.is_empty() {
        return;
    }
    print!("{text}");
    if !text.ends_with('\n') {
        println!();
    }
    let _ = std::io::stdout().flush();
}

/// 把一段输出写到 stderr。
fn eprint_stream(text: &str) {
    if text.is_empty() {
        return;
    }
    eprint!("{text}");
    if !text.ends_with('\n') {
        eprintln!();
    }
    let _ = std::io::stderr().flush();
}

/// 代理拒绝了请求：把理由原样说出来（代理的理由里不会带明文）。
fn describe_failure(status: u16, body: &str) -> String {
    let reason = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|json| {
            json.get("reason")
                .and_then(|value| value.as_str())
                .map(str::to_owned)
        });
    match reason {
        Some(reason) => {
            format!("代理拒绝了请求（{status}）：{reason} / the agent proxy refused the request")
        }
        None => format!("代理返回 {status} / the agent proxy answered with status {status}"),
    }
}

/// 一次最简的 HTTP/1.1 请求。
///
/// 只够跟本机代理说话：不重定向、不 TLS、不加代理头——代理就在回环上，
/// 越简单越不容易出错。
fn http(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<&str>,
    timeout: Option<Duration>,
) -> Result<(u16, String), String> {
    let payload = body.unwrap_or("");
    let mut stream = TcpStream::connect(("127.0.0.1", endpoint.port)).map_err(|err| {
        format!(
            "连不上拾笺代理（127.0.0.1:{}）：{err} / cannot reach the agent proxy; is Shijian running with the agent proxy on?",
            endpoint.port
        )
    })?;
    if let Some(timeout) = timeout {
        let _ = stream.set_read_timeout(Some(timeout));
    }
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{payload}",
        port = endpoint.port,
        token = endpoint.token,
        len = payload.len(),
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| format!("请求发送失败 / cannot send the request: {err}"))?;
    let _ = stream.flush();
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|err| format!("读取响应失败 / cannot read the response: {err}"))?;
    parse_response(&raw)
}

/// 把原始字节解析成状态码与响应体。
fn parse_response(raw: &[u8]) -> Result<(u16, String), String> {
    let text = String::from_utf8_lossy(raw);
    let Some(split) = text.find("\r\n\r\n") else {
        return Err("代理返回的不是 HTTP 响应 / the proxy did not answer with HTTP".into());
    };
    let head = &text[..split];
    let body = &text[split + 4..];
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "无法解析 HTTP 状态行 / cannot parse the HTTP status line".to_string())?;
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked(body)?
    } else {
        body.to_owned()
    };
    Ok((status, body))
}

/// 解分块传输的响应体。
fn decode_chunked(body: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = body;
    while let Some(line_end) = rest.find("\r\n") {
        let size_line = rest[..line_end].split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_line, 16)
            .map_err(|_| "无法解析分块长度 / cannot parse the chunk size".to_string())?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size {
            return Err("分块响应不完整 / the chunked response is truncated".into());
        }
        out.push_str(&rest[..size]);
        rest = &rest[size..];
        if rest.starts_with("\r\n") {
            rest = &rest[2..];
        }
    }
    Ok(out)
}
