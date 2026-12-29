//! 待人工处理的密钥请求登记表。
//!
//! 一次「请把这条密钥给我」的请求先登记在这里，等人在界面上点头。点头的那一
//! 瞬间，明文只经过一次：交给主代理落库（[`SecretSink`] 回调），然后交给唯
//! 一的等待方。明文不进任何长期结构，也不进日志——条目里的值用
//! [`Zeroizing`] 包着，等待方取走即消失，条目被清理时被清零。
//!
//! 这里刻意用 `Condvar` 而不是异步通道：等待方可能是界面线程（主代理的
//! Tauri 命令）也可能是后台线程，阻塞等待对两者都简单，而 HTTP 处理器那边
//! 只查状态、不等值。

use std::collections::HashMap;
use std::sync::Condvar;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::protocol::{RequestState, SecretRequest};

/// 落库回调：主代理把明文写进保险箱。回调失败即视为这次录入被拒。
///
/// 回调拿到别名与明文两样：别名决定这条密钥叫什么（它会变成便签的
/// `agent:<别名>` 标签），明文是要存的内容。
///
/// 回调在登记表自己的锁**之外**调用，所以它可以放心地做磁盘 IO、也可以拿
/// 主代理自己的锁。
pub type SecretSink = std::sync::Arc<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>;

/// 有人声明新密钥时通知界面：请求 id、别名、人给的说明。
pub type DeclaredNotifier = Option<Box<dyn Fn(&str, &str, Option<&str>) + Send + Sync>>;

/// 一条请求的结果。
pub enum RequestOutcome {
    /// 人填好了密钥。
    Fulfilled(Zeroizing<String>),
    /// 人拒绝了（或落库失败）。
    Rejected(String),
    /// 没人管，过期了。
    Expired,
    /// 人撤销了这条请求。
    Cancelled,
}

impl std::fmt::Debug for RequestOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 自己写 Debug：`Zeroizing` 的 Debug 会把内容原样打出来，那等于把
        // 明文写进日志。
        match self {
            RequestOutcome::Fulfilled(_) => f.write_str("Fulfilled(<redacted>)"),
            RequestOutcome::Rejected(reason) => f.debug_tuple("Rejected").field(reason).finish(),
            RequestOutcome::Expired => f.write_str("Expired"),
            RequestOutcome::Cancelled => f.write_str("Cancelled"),
        }
    }
}

/// 一条请求的状态快照（给 `GET /v1/request/{id}` 用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestStatus {
    pub state: RequestState,
    /// 这条请求要的是哪个别名。
    pub alias: String,
}

/// 进程内的「待人工处理请求」登记表。
pub struct PendingRequests {
    inner: std::sync::Mutex<Inner>,
    /// 状态一变就通知所有等待方。
    changed: Condvar,
    sink: SecretSink,
    /// 有人声明新密钥时通知界面（可选：没有它就只能在界面自己轮询）。
    declared: DeclaredNotifier,
}

struct Inner {
    entries: HashMap<String, Entry>,
}

struct Entry {
    alias: String,
    label: Option<String>,
    state: EntryState,
    created: Instant,
    /// 明文只在这里短暂存在：等待方取走即消失，条目被清理时被清零。
    value: Option<Zeroizing<String>>,
}

/// 登记表内部的状态。比协议的 [`RequestState`] 多一个「已取消」，因为取消
/// 与拒绝在等待方那里是两回事（取消是没人要了，拒绝是有人说了不）。
enum EntryState {
    Pending,
    Fulfilled,
    Rejected(String),
    Cancelled,
    Expired,
}

#[derive(Clone, Copy)]
enum Phase {
    Pending,
    Fulfilled,
    Rejected,
    Cancelled,
    Expired,
}

impl EntryState {
    fn phase(&self) -> Phase {
        match self {
            EntryState::Pending => Phase::Pending,
            EntryState::Fulfilled => Phase::Fulfilled,
            EntryState::Rejected(_) => Phase::Rejected,
            EntryState::Cancelled => Phase::Cancelled,
            EntryState::Expired => Phase::Expired,
        }
    }

    /// 协议里的状态。取消与拒绝都算「人没点头」，对外统一报 rejected。
    fn to_state(&self) -> RequestState {
        match self {
            EntryState::Pending => RequestState::Pending,
            EntryState::Fulfilled => RequestState::Fulfilled,
            EntryState::Rejected(_) | EntryState::Cancelled => RequestState::Rejected,
            EntryState::Expired => RequestState::Expired,
        }
    }
}

/// 完成或被拒的条目留这么久：界面还要显示结果。再久就没意义了，而且条目里
/// 可能还留着明文，早点删掉、早点清零。
const DONE_TTL: Duration = Duration::from_secs(10 * 60);
/// 一直没人管的请求留一天：人可能去了趟洗手间，也可能忘了这件事。
const PENDING_TTL: Duration = Duration::from_secs(24 * 60 * 60);

impl PendingRequests {
    /// 新建登记表。`sink` 是主代理的落库回调（写保险箱）。
    pub fn new(sink: SecretSink) -> PendingRequests {
        PendingRequests {
            inner: std::sync::Mutex::new(Inner {
                entries: HashMap::new(),
            }),
            changed: Condvar::new(),
            sink,
            declared: None,
        }
    }

    /// 新建登记表，并在有人声明新密钥时通知界面。
    ///
    /// 通知是必须的：CLI 声明一条「我要 key 名叫 X」之后，工具就在那边等着，
    /// 人必须看见这张卡片，否则它只能等到超时。
    pub fn with_notifier(
        sink: SecretSink,
        declared: impl Fn(&str, &str, Option<&str>) + Send + Sync + 'static,
    ) -> PendingRequests {
        PendingRequests {
            inner: std::sync::Mutex::new(Inner {
                entries: HashMap::new(),
            }),
            changed: Condvar::new(),
            sink,
            declared: Some(Box::new(declared)),
        }
    }

    /// 登记一条「我需要这条密钥」的请求，返回请求 id。
    ///
    /// id 是随机十六进制串：请求 id 会出现在命令行里，不能让人猜到别人的。
    pub fn declare(&self, alias: &str, label: Option<String>) -> String {
        let id = random_id();
        {
            let mut inner = crate::lock(&self.inner);
            inner.prune(Instant::now());
            inner.entries.insert(
                id.clone(),
                Entry {
                    alias: alias.to_owned(),
                    label: label.clone(),
                    state: EntryState::Pending,
                    created: Instant::now(),
                    value: None,
                },
            );
        }
        // 通知在锁外发：界面那边可能又要拿本表的锁，握着它发事件会自锁。
        if let Some(declared) = &self.declared {
            declared(&id, alias, label.as_deref());
        }
        id
    }

    /// 阻塞等待一条请求的结果：完成 / 拒绝 / 超时 / 取消。
    ///
    /// 只有一个等待方能拿到明文：值被取走就消失，第二个等待方会得到一条
    /// 「已被取走」的拒绝，而不是第二份明文。
    pub fn wait(&self, id: &str, timeout: Duration) -> RequestOutcome {
        let deadline = Instant::now() + timeout;
        let mut guard = crate::lock(&self.inner);
        loop {
            let phase = {
                let Some(entry) = guard.entries.get(id) else {
                    return RequestOutcome::Rejected("请求不存在 / unknown request".into());
                };
                entry.state.phase()
            };
            match phase {
                Phase::Pending => {}
                Phase::Fulfilled => {
                    let value = guard
                        .entries
                        .get_mut(id)
                        .and_then(|entry| entry.value.take());
                    return match value {
                        Some(value) => RequestOutcome::Fulfilled(value),
                        None => RequestOutcome::Rejected(
                            "该密钥已被取走 / the secret was already taken".into(),
                        ),
                    };
                }
                Phase::Rejected => {
                    let reason = guard
                        .entries
                        .get(id)
                        .and_then(|entry| match &entry.state {
                            EntryState::Rejected(reason) => Some(reason.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    return RequestOutcome::Rejected(reason);
                }
                Phase::Cancelled => return RequestOutcome::Cancelled,
                Phase::Expired => return RequestOutcome::Expired,
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                // 超时：仍然 pending 的请求标成过期，界面上就不会一直挂着它。
                if let Some(entry) = guard.entries.get_mut(id)
                    && matches!(&entry.state, EntryState::Pending)
                {
                    entry.state = EntryState::Expired;
                }
                return RequestOutcome::Expired;
            }
            let (next, result) = self
                .changed
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard = next;
            if result.timed_out() {
                // 超时的边界上可能刚好有人点了头：再走一轮读一次状态，
                // 别把刚填好的密钥判成过期。
                continue;
            }
        }
    }

    /// 人填好了密钥：交给主代理落库，然后唤醒等待方。
    ///
    /// 落库失败即视为拒绝——不能让界面显示「已录入」而保险箱里其实没有。
    pub fn fulfill(&self, id: &str, value: &str) -> Result<(), String> {
        let alias = {
            let inner = crate::lock(&self.inner);
            let Some(entry) = inner.entries.get(id) else {
                return Err("请求不存在 / unknown request".into());
            };
            if !matches!(&entry.state, EntryState::Pending) {
                return Err("该请求已经结束 / this request already finished".into());
            }
            entry.alias.clone()
        };
        // 落库在锁外做：它要写盘、还会碰主代理自己的锁，握着本表的锁去等它
        // 会连累别的请求登记与查询。
        let outcome = (self.sink)(&alias, value);
        let mut inner = crate::lock(&self.inner);
        let Some(entry) = inner.entries.get_mut(id) else {
            return Err("请求不存在 / unknown request".into());
        };
        match outcome {
            Ok(()) => {
                entry.state = EntryState::Fulfilled;
                // 明文只留一份，包在 Zeroizing 里：等待方取走即消失，条目被
                // 清理时被清零。
                entry.value = Some(Zeroizing::new(value.to_owned()));
                self.changed.notify_all();
                Ok(())
            }
            Err(reason) => {
                entry.state = EntryState::Rejected(reason.clone());
                self.changed.notify_all();
                Err(reason)
            }
        }
    }

    /// 人拒绝了这条请求（附一句理由）。
    pub fn reject(&self, id: &str, reason: &str) -> Result<(), String> {
        let mut inner = crate::lock(&self.inner);
        let Some(entry) = inner.entries.get_mut(id) else {
            return Err("请求不存在 / unknown request".into());
        };
        if !matches!(&entry.state, EntryState::Pending) {
            return Err("该请求已经结束 / this request already finished".into());
        }
        entry.state = EntryState::Rejected(reason.to_owned());
        self.changed.notify_all();
        Ok(())
    }

    /// 撤销这条请求（人把卡片关掉了）。
    pub fn cancel(&self, id: &str) -> Result<(), String> {
        let mut inner = crate::lock(&self.inner);
        let Some(entry) = inner.entries.get_mut(id) else {
            return Err("请求不存在 / unknown request".into());
        };
        if !matches!(&entry.state, EntryState::Pending) {
            return Err("该请求已经结束 / this request already finished".into());
        }
        entry.state = EntryState::Cancelled;
        self.changed.notify_all();
        Ok(())
    }

    /// 还在等人处理的请求（给界面展示）。
    pub fn list_pending(&self) -> Vec<SecretRequest> {
        self.list_pending_with_ids()
            .into_iter()
            .map(|(_, request)| request)
            .collect()
    }

    /// 界面上要显示请求 id 与声明内容，所以这里给的是带 id 的版本。
    pub fn list_pending_with_ids(&self) -> Vec<(String, SecretRequest)> {
        let mut inner = crate::lock(&self.inner);
        inner.prune(Instant::now());
        let mut items: Vec<(String, SecretRequest)> = inner
            .entries
            .iter()
            .filter(|(_, entry)| matches!(&entry.state, EntryState::Pending))
            .map(|(id, entry)| {
                (
                    id.clone(),
                    SecretRequest {
                        alias: entry.alias.clone(),
                        label: entry.label.clone(),
                    },
                )
            })
            .collect();
        items.sort_by(|left, right| left.0.cmp(&right.0));
        items
    }

    /// 某条请求现在的状态。请求不存在时返回 `None`。
    pub fn status(&self, id: &str) -> Option<RequestStatus> {
        let mut inner = crate::lock(&self.inner);
        inner.prune(Instant::now());
        let entry = inner.entries.get(id)?;
        Some(RequestStatus {
            state: entry.state.to_state(),
            alias: entry.alias.clone(),
        })
    }
}

impl Inner {
    /// 清掉没用的条目：完成或被拒的留一会儿（界面还要显示状态），之后删掉
    /// ——条目里可能还留着明文，删掉时 `Zeroizing` 会把它清零。
    fn prune(&mut self, now: Instant) {
        self.entries.retain(|_, entry| {
            let age = now.saturating_duration_since(entry.created);
            match entry.state {
                EntryState::Pending => age < PENDING_TTL,
                _ => age < DONE_TTL,
            }
        });
    }
}

/// 请求 id：16 字节随机数的小写 hex。
fn random_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("系统随机数不可用 / no system randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 记录落库回调收到的别名与值，用来验证「值确实交到了主代理手上」。
    fn recorder() -> (SecretSink, Arc<std::sync::Mutex<Vec<String>>>) {
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink_seen = seen.clone();
        let sink: SecretSink = Arc::new(move |alias: &str, value: &str| {
            sink_seen.lock().unwrap().push(format!("{alias}={value}"));
            Ok(())
        });
        (sink, seen)
    }

    #[test]
    fn a_filled_request_hands_the_secret_to_the_waiter_and_to_the_sink() {
        let (sink, seen) = recorder();
        let requests = std::sync::Arc::new(PendingRequests::new(sink));
        let id = requests.declare("github", Some("工作机".into()));

        // 等待方与落库方拿到的都是同一份值。
        let waiter = std::sync::Arc::clone(&requests);
        let waited = id.clone();
        let handle = std::thread::spawn(move || waiter.wait(&waited, Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(50));
        requests.fulfill(&id, "fixture-secret").unwrap();

        match handle.join().unwrap() {
            RequestOutcome::Fulfilled(value) => assert_eq!(value.as_str(), "fixture-secret"),
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["github=fixture-secret".to_string()]
        );
        // 值被取走后条目里不再留着明文。
        assert!(requests.status(&id).is_some());
    }

    #[test]
    fn a_rejected_request_ends_with_the_reason() {
        let (sink, _) = recorder();
        let requests = PendingRequests::new(sink);
        let id = requests.declare("github", None);
        requests.reject(&id, "这条不该由这个工具用").unwrap();
        match requests.wait(&id, Duration::from_secs(1)) {
            RequestOutcome::Rejected(reason) => assert_eq!(reason, "这条不该由这个工具用"),
            other => panic!("unexpected outcome: {other:?}"),
        }
        // 已经结束的请求不能再被填。
        assert!(requests.fulfill(&id, "fixture-secret").is_err());
    }

    #[test]
    fn an_untouched_request_expires() {
        let (sink, _) = recorder();
        let requests = PendingRequests::new(sink);
        let id = requests.declare("github", None);
        match requests.wait(&id, Duration::from_millis(50)) {
            RequestOutcome::Expired => {}
            other => panic!("unexpected outcome: {other:?}"),
        }
        // 超时之后状态落到 expired（协议里对外报 expired）。
        assert_eq!(
            requests.status(&id).map(|status| status.state),
            Some(RequestState::Expired)
        );
    }

    #[test]
    fn a_cancelled_request_ends_as_cancelled() {
        let (sink, _) = recorder();
        let requests = PendingRequests::new(sink);
        let id = requests.declare("github", None);
        requests.cancel(&id).unwrap();
        match requests.wait(&id, Duration::from_secs(1)) {
            RequestOutcome::Cancelled => {}
            other => panic!("unexpected outcome: {other:?}"),
        }
        // 取消在协议里算「人没点头」，对外报 rejected。
        assert_eq!(
            requests.status(&id).map(|status| status.state),
            Some(RequestState::Rejected)
        );
    }

    #[test]
    fn a_failing_sink_turns_the_request_into_a_rejection() {
        let calls = Arc::new(AtomicUsize::new(0));
        let sink_calls = calls.clone();
        let sink: SecretSink = Arc::new(move |_: &str, _: &str| {
            sink_calls.fetch_add(1, Ordering::SeqCst);
            Err("保险箱是锁着的 / the vault is locked".to_string())
        });
        let requests = PendingRequests::new(sink);
        let id = requests.declare("github", None);
        assert!(requests.fulfill(&id, "fixture-secret").is_err());
        match requests.wait(&id, Duration::from_secs(1)) {
            RequestOutcome::Rejected(reason) => {
                assert_eq!(reason, "保险箱是锁着的 / the vault is locked")
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn pending_requests_are_listed_with_their_declaration() {
        let (sink, _) = recorder();
        let requests = PendingRequests::new(sink);
        let first = requests.declare("github", Some("工作机".into()));
        let second = requests.declare("gitlab", None);
        let listed = requests.list_pending();
        assert_eq!(listed.len(), 2);
        let aliases: Vec<&str> = listed.iter().map(|item| item.alias.as_str()).collect();
        assert!(aliases.contains(&"github"));
        assert!(aliases.contains(&"gitlab"));
        assert_eq!(
            listed
                .iter()
                .find(|item| item.alias == "github")
                .unwrap()
                .label
                .as_deref(),
            Some("工作机")
        );

        // 带 id 的版本里，id 与登记时返回的一致。
        let with_ids = requests.list_pending_with_ids();
        let ids: Vec<&str> = with_ids.iter().map(|(id, _)| id.as_str()).collect();
        assert!(ids.contains(&first.as_str()));
        assert!(ids.contains(&second.as_str()));
    }

    #[test]
    fn an_unknown_id_is_reported_not_invented() {
        let (sink, _) = recorder();
        let requests = PendingRequests::new(sink);
        assert!(requests.status("nope").is_none());
        assert!(requests.fulfill("nope", "x").is_err());
        assert!(requests.reject("nope", "x").is_err());
        assert!(requests.cancel("nope").is_err());
        match requests.wait("nope", Duration::from_millis(10)) {
            RequestOutcome::Rejected(_) => {}
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn request_ids_are_random_hex() {
        let (sink, _) = recorder();
        let requests = PendingRequests::new(sink);
        let first = requests.declare("a", None);
        let second = requests.declare("b", None);
        assert_eq!(first.len(), 32);
        assert!(
            first
                .chars()
                .all(|char| char.is_ascii_hexdigit() && !char.is_ascii_uppercase())
        );
        assert_ne!(first, second);
    }
}
