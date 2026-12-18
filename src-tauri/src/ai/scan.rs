//! 批量 AI 巡检的通用通路：挑便签 → 外发闸门 → 顺序调用 → 收集候选。
//!
//! 一条巡检只需要提供四件事：这条便签值不值得发、提示词怎么拼、回复怎么解析、
//! 解析出来的条目要不要（二次筛选）。挑目标、限流保护、跳过与失败计数、
//! 锁纪律都在这里，各巡检不必各写一遍。
//!
//! 两条约束由本模块统一保证，不依赖调用方自觉：
//! - **只产出候选，永不写库**：要不要落成数据由用户点「接受」决定；
//! - **顺序调用、条数封顶**：一次巡检就是 N 次计费请求，宁可慢也不要被限流。

use super::client::ChatMessage;
use super::commands::{rag_allowed, send_chat};
use super::config::AiKey;
use super::display_title;
use super::policy::{self, OutboundPolicy};
use crate::AppState;
use crate::settings::AiRoleConfig;

/// 一次巡检默认检查多少条便签。
pub const SCAN_DEFAULT: usize = 12;
/// 一次巡检最多检查多少条便签：每次都是一次计费请求，必须封顶。
pub const SCAN_MAX: usize = 30;

/// 一条命中的候选：来自哪条便签，以及该巡检自己解析出来的内容。
pub struct ScanHit<T> {
    pub rel_path: String,
    pub title: String,
    pub item: T,
}

/// 一轮巡检的结果统计。
pub struct ScanOutcome<T> {
    pub candidates: Vec<ScanHit<T>>,
    /// 实际发出过请求的便签数。
    pub scanned: usize,
    /// 因为正文不达标或不可外发而跳过的便签数。
    pub skipped: usize,
    /// 请求失败的便签数；其余便签照常巡检。
    pub failed: usize,
    /// Notes whose body exceeded `MAX_NOTE_CHARS` and were analyzed truncated.
    pub truncated: usize,
}

/// 一次巡检的定义。字段是函数指针而非闭包：巡检是静态配置，没有捕获需求。
pub struct ScanTask<T> {
    /// 最多真正检查多少条便签。
    pub limit: usize,
    /// 是否把「密钥」分类的便签也纳入目标（密钥巡检要，普通巡检不要）。
    pub include_secret: bool,
    /// 这条便签值不值得发一次请求。
    pub worth: fn(&str) -> bool,
    /// 拼一次请求的消息。
    pub prompt: fn(Option<&str>, &str) -> Vec<ChatMessage>,
    /// 解析回复；`None` 视为没有结果（不记为失败）。
    pub parse: fn(&str) -> Option<Vec<T>>,
    /// 二次筛选：拿到便签正文与解析结果，决定这条候选要不要。
    pub keep: fn(&str, &T) -> bool,
    pub temperature: f32,
    pub max_tokens: u32,
}

/// 跑一轮巡检。调用方负责前置的启用/密钥/外发确认检查。
pub async fn run<T>(
    state: &AppState,
    cfg: &AiRoleConfig,
    key: &Option<AiKey>,
    policy: OutboundPolicy,
    task: ScanTask<T>,
) -> ScanOutcome<T> {
    let mut outcome = ScanOutcome {
        candidates: Vec::new(),
        scanned: 0,
        skipped: 0,
        failed: 0,
        truncated: 0,
    };
    // Candidates are read in pages of paths only (no bodies): a fixed window
    // of 4×limit used to stop forever once its recent entries were all
    // skipped. Keep paging until enough notes were actually scanned or the
    // index is exhausted.
    let page_size = task.limit.saturating_mul(4).max(32);
    let mut offset = 0usize;
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    'pages: loop {
        let targets = {
            let core = crate::lock(&state.core);
            core.index
                .list_scan_paths(page_size, offset, task.include_secret)
        };
        let got = targets.len();
        for rel_path in targets {
            if !visited.insert(rel_path.clone()) {
                continue;
            }
            if outcome.scanned >= task.limit {
                break 'pages;
            }
            // 锁内取正文并判定能不能发出去；await 期间不持锁。
            let note = {
                let core = crate::lock(&state.core);
                core.get(&rel_path).ok().and_then(|record| {
                    (rag_allowed(&record, policy) && (task.worth)(&record.body))
                        .then(|| (record.note.source_title.clone(), record.body.clone()))
                })
            };
            let Some((title, body)) = note else {
                outcome.skipped += 1;
                continue;
            };
            if body.chars().count() > policy::MAX_NOTE_CHARS {
                outcome.truncated += 1;
            }
            outcome.scanned += 1;
            // 超长正文只把前 MAX_NOTE_CHARS 喂给模型，避免撑爆上下文或被服务端截断；
            // 本地 keep 判定仍用完整 body。
            let prompt_body = policy::truncate_for_prompt(&body);
            let messages = (task.prompt)(title.as_deref(), &prompt_body);
            let items =
                match send_chat(cfg, key, &messages, task.temperature, task.max_tokens).await {
                    Ok(chat) => (task.parse)(&chat.content).unwrap_or_default(),
                    // 单条失败不中断整轮：其余便签照常巡检。
                    Err(_) => {
                        outcome.failed += 1;
                        continue;
                    }
                };
            let title = display_title(title.as_deref()).to_string();
            for item in items {
                if !(task.keep)(&body, &item) {
                    continue;
                }
                outcome.candidates.push(ScanHit {
                    rel_path: rel_path.clone(),
                    title: title.clone(),
                    item,
                });
            }
        }
        if got < page_size {
            break;
        }
        offset += got;
    }
    outcome
}
