//! 整理与待办提取的提示词，以及从模型回复中提取 JSON 的容错解析。

use serde::{Deserialize, Serialize};

use super::client::ChatMessage;
use super::display_title;

/// 整理结果。字段缺失时按空值处理，避免模型少写字段导致整体解析失败。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrganizeResult {
    pub summary: String,
    pub keywords: Vec<String>,
    pub todos: Vec<String>,
}

/// 整理便签：要求只输出 `{"summary","keywords","todos"}` 的 JSON。
pub fn organize_messages(title: Option<&str>, body: &str) -> Vec<ChatMessage> {
    let system = concat!(
        "你是笔记整理助手。阅读用户提供的便签，输出一个 JSON 对象，包含字段：",
        "summary（不超过 80 字的中文摘要）、keywords（关键词字符串数组）、",
        "todos（从便签中提取的可执行待办字符串数组，没有则为空数组）。",
        "只输出 JSON，不要输出解释、前后缀或 Markdown 代码块。"
    );
    let user = format!("标题：{}\n\n正文：\n{}", display_title(title), body);
    vec![
        ChatMessage::text("system", system),
        ChatMessage::text("user", user),
    ]
}

/// 从便签中抽出的一条待办：文本 + 可选的截止日期（`YYYY-MM-DD`）。
///
/// `due` 只在模型给出**真实存在**的日期时保留，编造的日期一律丢弃——写进
/// 便签后它会被到期提醒当作事实，宁可没有日期，也不能有错日期。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtractedTodo {
    pub text: String,
    pub due: Option<String>,
}

/// 提取待办：要求只输出 `[{"text","due"}]` 的 JSON 数组。
pub fn todos_messages(title: Option<&str>, body: &str) -> Vec<ChatMessage> {
    let system = concat!(
        "你是待办提取助手。请从用户提供的便签中提取可执行的待办事项，",
        "输出一个 JSON 数组，每个元素形如 {\"text\":\"交季度报表\",\"due\":\"2026-12-20\"}。",
        "text 是待办本身（不要带日期）；due 是便签里能明确推断的截止日期，格式 YYYY-MM-DD，",
        "推断不出就填 null，不要猜测。没有待办时输出 []。",
        "只输出 JSON，不要输出解释、前后缀或 Markdown 代码块。"
    );
    let user = format!("标题：{}\n\n正文：\n{}", display_title(title), body);
    vec![
        ChatMessage::text("system", system),
        ChatMessage::text("user", user),
    ]
}

/// 去掉 Markdown 代码围栏，便于后续定位 JSON。
fn strip_fences(text: &str) -> String {
    text.replace("```json", "")
        .replace("```JSON", "")
        .replace("```", "")
}

/// 在文本中定位第一个（可能嵌套的）平衡括号片段，字符串与转义内的括号不计。
fn extract_balanced(text: &str, open: char, close: char) -> Option<String> {
    let cleaned = strip_fences(text);
    let start = cleaned.find(open)?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in cleaned[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
        } else if ch == open {
            depth += 1;
        } else if ch == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                let end = start + offset + ch.len_utf8();
                return Some(cleaned[start..end].to_string());
            }
        }
    }
    None
}

/// 提取第一个平衡的 `{…}` JSON 对象。
pub fn extract_json_object(text: &str) -> Option<String> {
    extract_balanced(text, '{', '}')
}

/// 提取第一个平衡的 `[…]` JSON 数组。
pub fn extract_json_array(text: &str) -> Option<String> {
    extract_balanced(text, '[', ']')
}

/// 解析整理结果；不是合法 JSON 时返回 `None`。
pub fn parse_organize(reply: &str) -> Option<OrganizeResult> {
    let json = extract_json_object(reply)?;
    let value: serde_json::Value = serde_json::from_str(&json).ok()?;
    if let Ok(strict) = serde_json::from_value::<OrganizeResult>(value.clone()) {
        return Some(strict);
    }
    // Lenient pass: models often drift on a field's type (`keywords: "a,b"`,
    // todos as objects, a numeric flag). Parse field by field instead of
    // discarding the whole answer.
    let object = value.as_object()?;
    let summary = match object.get("summary") {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => String::new(),
    };
    let keywords = string_items(object.get("keywords"));
    let todos = todo_strings(object.get("todos"));
    if summary.is_empty() && keywords.is_empty() && todos.is_empty() {
        return None;
    }
    Some(OrganizeResult {
        summary,
        keywords,
        todos,
    })
}

fn string_items(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                serde_json::Value::String(text) => Some(text.trim().to_owned()),
                serde_json::Value::Object(map) => map
                    .get("text")
                    .or_else(|| map.get("title"))
                    .or_else(|| map.get("content"))
                    .or_else(|| map.get("name"))
                    .and_then(|value| value.as_str())
                    .map(|text| text.trim().to_owned()),
                _ => None,
            })
            .filter(|text| !text.is_empty())
            .collect(),
        Some(serde_json::Value::String(text)) => text
            .split([',', '，', ';', '；', '\n', '、'])
            .map(|item| item.trim().trim_start_matches('#').trim().to_owned())
            .filter(|item| !item.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn todo_strings(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|item| parse_todo_item(item.clone()).map(|todo| todo.text))
            .filter(|text| !text.is_empty())
            .collect(),
        Some(serde_json::Value::String(text)) => text
            .split(['\n', '；', ';'])
            .map(|item| {
                item.trim()
                    .trim_start_matches(['-', '*', '•'])
                    .trim()
                    .to_owned()
            })
            .filter(|item| !item.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// 解析待办数组；不是合法 JSON 数组时返回 `None`。
///
/// 兼容模型偶尔退回的纯字符串数组（`["a","b"]`），此时日期为空。
pub fn parse_todos(reply: &str) -> Option<Vec<ExtractedTodo>> {
    let json = extract_json_array(reply)?;
    parse_todos_json(&json)
}

fn parse_todos_json(json: &str) -> Option<Vec<ExtractedTodo>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let values: Vec<serde_json::Value> = match value {
        serde_json::Value::Array(items) => items,
        serde_json::Value::Object(map) => map
            .get("todos")
            .or_else(|| map.get("items"))
            .or_else(|| map.get("tasks"))
            .and_then(|inner| inner.as_array())
            .cloned()
            .unwrap_or_default(),
        _ => return None,
    };
    Some(values.into_iter().filter_map(parse_todo_item).collect())
}

fn parse_todo_item(value: serde_json::Value) -> Option<ExtractedTodo> {
    match value {
        serde_json::Value::String(text) => {
            let text = text.trim().to_string();
            (!text.is_empty()).then_some(ExtractedTodo { text, due: None })
        }
        serde_json::Value::Object(map) => {
            let get_str = |keys: &[&str]| {
                keys.iter()
                    .find_map(|key| map.get(*key).and_then(|value| value.as_str()))
                    .map(|text| text.trim().to_owned())
                    .filter(|text| !text.is_empty())
            };
            let text = get_str(&["text", "title", "content", "task", "name"])?;
            if text.is_empty() {
                return None;
            }
            let due = get_str(&["due", "dueDate", "deadline", "date", "截止日期"])
                .and_then(|due| valid_due(&due));
            Some(ExtractedTodo { text, due })
        }
        _ => None,
    }
}

/// 只接受真实存在的 `YYYY-MM-DD`：月份 1–12、日期不超过当月天数（含闰年）。
fn valid_due(text: &str) -> Option<String> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: u32 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    let leap = year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400);
    let longest = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (day >= 1 && day <= longest).then(|| text.to_string())
}

/// 捕获判断结果。字段缺失时按空值处理；`kind` 仅接受 `secret|link|note`。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClassifyResult {
    pub kind: String,
    pub excerpt: bool,
    pub reason: String,
}

/// 捕获判断：要求只输出 `{"kind","excerpt","reason"}` 的 JSON。
pub fn classify_messages(
    title: Option<&str>,
    source_url: Option<&str>,
    body: &str,
) -> Vec<ChatMessage> {
    let system = concat!(
        "你是便签分类助手。阅读用户提供的便签，输出一个 JSON 对象，包含字段：",
        "kind（\"secret\" 表示包含密钥、口令或凭证；\"link\" 表示内容以链接为主；",
        "其它情况为 \"note\"）、excerpt（布尔值，表示这段内容是否摘自他人或外部材料）、",
        "reason（不超过 40 字的中文理由）。",
        "只输出 JSON，不要输出解释、前后缀或 Markdown 代码块。"
    );
    let mut user = String::new();
    if let Some(title) = title.filter(|title| !title.trim().is_empty()) {
        user.push_str(&format!("来源标题：{title}\n"));
    }
    if let Some(url) = source_url.and_then(super::policy::sanitize_outbound_url) {
        user.push_str(&format!("来源链接：{url}\n"));
    }
    user.push_str(&format!("正文：\n{body}"));
    vec![
        ChatMessage::text("system", system),
        ChatMessage::text("user", user),
    ]
}

/// 解析捕获判断结果；`kind` 不在白名单内或不是合法 JSON 时返回 `None`。
pub fn parse_classify(reply: &str) -> Option<ClassifyResult> {
    let json = extract_json_object(reply)?;
    let value: serde_json::Value = serde_json::from_str(&json).ok()?;
    if let Ok(result) = serde_json::from_value::<ClassifyResult>(value.clone())
        && matches!(result.kind.as_str(), "secret" | "link" | "note")
    {
        return Some(result);
    }
    let object = value.as_object()?;
    let kind = object
        .get("kind")
        .or_else(|| object.get("category"))
        .and_then(|value| value.as_str())
        .map(|kind| kind.trim().to_ascii_lowercase())?;
    if !matches!(kind.as_str(), "secret" | "link" | "note") {
        return None;
    }
    let excerpt = match object.get("excerpt") {
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(serde_json::Value::String(text)) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "true" | "yes" | "1"
        ),
        Some(serde_json::Value::Number(number)) => {
            number.as_f64().is_some_and(|value| value != 0.0)
        }
        _ => false,
    };
    let reason = match object.get("reason") {
        Some(serde_json::Value::String(text)) => text.clone(),
        _ => String::new(),
    };
    Some(ClassifyResult {
        kind,
        excerpt,
        reason,
    })
}

/// 采集理解结果：捕获判断、几条要点与标签候选。字段缺失时按空值处理。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureResult {
    /// 分类无法识别时只丢弃分类，不影响同一回复里的摘要与标签。
    pub kind: Option<String>,
    pub excerpt: bool,
    pub reason: String,
    pub summary: Vec<String>,
    pub tags: Vec<String>,
}

/// 摘要最多几条、每条最多几个字：面板里是速览，不是重写一遍正文。
pub const BLURB_LINES: usize = 3;
pub const BLURB_LINE_CHARS: usize = 60;
/// 标签候选最多几个、每个最多几个字。
pub const BLURB_TAGS: usize = 5;
pub const BLURB_TAG_CHARS: usize = 12;

/// 采集即理解：一次请求同时完成捕获判断、要点与标签建议。
pub fn capture_messages(
    title: Option<&str>,
    source_url: Option<&str>,
    body: &str,
    known_tags: &[String],
) -> Vec<ChatMessage> {
    let system = concat!(
        "你是剪藏理解助手。用户刚保存了一段剪藏，请阅读并输出一个 JSON 对象，包含字段：",
        "kind（\"secret\" 表示包含密钥、口令或凭证；\"link\" 表示内容以链接为主；",
        "其它情况为 \"note\"）、excerpt（布尔值，表示这段内容是否摘自他人或外部材料）、",
        "reason（不超过 40 字的中文分类理由）、",
        "summary（字符串数组，最多 3 条，每条不超过 30 字，按重要性说明这段内容讲了什么），",
        "tags（字符串数组，2 到 5 个中文短标签，每个不超过 8 个字，不带 # 号，",
        "用于日后归类去重，不要出现“笔记”“文章”“内容”这类没有信息量的词）。",
        "已有标签与内容相符时必须优先原样复用，只有都不合适时才新建，避免近义标签碎片化。",
        "只输出 JSON，不要输出解释、前后缀或 Markdown 代码块。"
    );
    let mut user = String::new();
    if let Some(title) = title.filter(|title| !title.trim().is_empty()) {
        user.push_str(&format!("来源标题：{title}\n"));
    }
    if let Some(url) = source_url.and_then(super::policy::sanitize_outbound_url) {
        user.push_str(&format!("来源链接：{url}\n"));
    }
    let known_tags = crate::note::normalize_tags(known_tags.to_vec());
    if !known_tags.is_empty() {
        user.push_str(&format!("已有标签：\n{}\n", known_tags.join("、")));
    }
    user.push_str(&format!("正文：\n{body}"));
    vec![
        ChatMessage::text("system", system),
        ChatMessage::text("user", user),
    ]
}

/// 解析采集理解结果；不是合法 JSON 时返回 `None`。
/// `kind` 不在白名单内时仅将其置空，保留同一回复里的其它理解结果。
///
/// 裁剪与去重在这里做，而不是信任模型：条数和长度直接决定面板会不会溢出，
/// 标签还要和便签自己的标签规则（去 `#`、忽略大小写去重）保持一致，否则点
/// 采纳时会存下一个和已有标签只差一个 `#` 的重复项。
pub fn parse_capture(reply: &str) -> Option<CaptureResult> {
    let json = extract_json_object(reply)?;
    // 先解成宽松的 Value，再按字段提取：模型偶尔把 summary/tags 输出成字符串、
    // 把 excerpt 输出成 "false"，严格 serde 会整条失败，连合法的 kind 一起丢。
    // 单字段类型漂移只丢弃该字段，不影响其它字段（A11）。
    let value: serde_json::Value = serde_json::from_str(&json).ok()?;
    let obj = value.as_object()?;

    let kind = obj
        .get("kind")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|kind| matches!(kind.as_str(), "secret" | "link" | "note"));

    let excerpt = match obj.get("excerpt") {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::String(s)) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
        }
        _ => false,
    };

    let reason = obj
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let raw_summary: Vec<String> = match obj.get("summary") {
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        _ => Vec::new(),
    };
    let summary = raw_summary
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(|line| line.chars().take(BLURB_LINE_CHARS).collect::<String>())
        .take(BLURB_LINES)
        .collect();

    let raw_tags: Vec<String> = match obj.get("tags") {
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        _ => Vec::new(),
    };
    let tags = crate::note::normalize_tags(raw_tags)
        .into_iter()
        .map(|tag| tag.chars().take(BLURB_TAG_CHARS).collect::<String>())
        .take(BLURB_TAGS)
        .collect();

    Some(CaptureResult {
        kind,
        excerpt,
        reason,
        summary,
        tags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_json_handles_fences_and_prose() {
        assert_eq!(
            extract_json_object("```json\n{\"a\":1}\n```").as_deref(),
            Some("{\"a\":1}")
        );
        assert_eq!(
            extract_json_object("说明如下：{\"a\":1} 完毕").as_deref(),
            Some("{\"a\":1}")
        );
        assert_eq!(extract_json_object("no json"), None);
    }

    #[test]
    fn parse_organize_accepts_wrapped_json_only() {
        let r = parse_organize(
            "```json\n{\"summary\":\"s\",\"keywords\":[\"a\"],\"todos\":[\"t1\"]}\n```",
        )
        .unwrap();
        assert_eq!(r.summary, "s");
        assert_eq!(r.keywords, vec!["a"]);
        assert_eq!(r.todos, vec!["t1"]);
        assert!(parse_organize("not json").is_none());
    }

    #[test]
    fn parse_capture_survives_field_type_drift() {
        // 模型把 summary/tags 输出成字符串、excerpt 输出成 "false"：严格 serde 会
        // 整条失败，宽松解析应只丢弃类型不对的字段，保留 kind/reason（A11）。
        let r = parse_capture(
            r#"{"kind":"secret","excerpt":"false","reason":"含密钥","summary":"单条摘要","tags":"工作"}"#,
        )
        .unwrap();
        assert_eq!(r.kind.as_deref(), Some("secret"));
        assert!(!r.excerpt);
        assert_eq!(r.reason, "含密钥");
        assert_eq!(r.summary, vec!["单条摘要"]);
        assert_eq!(r.tags, vec!["工作"]);
    }

    #[test]
    fn parse_capture_keeps_other_fields_when_kind_invalid() {
        // kind 不在白名单只置空 kind，不影响摘要/标签。
        let r = parse_capture(
            r#"{"kind":"weird","excerpt":true,"reason":"r","summary":["a","b"],"tags":["t1","t2"]}"#,
        )
        .unwrap();
        assert_eq!(r.kind, None);
        assert!(r.excerpt);
        assert_eq!(r.summary, vec!["a", "b"]);
        assert_eq!(r.tags, vec!["t1", "t2"]);
    }

    #[test]
    fn parse_todos_reads_arrays_in_code_fences() {
        let todos = parse_todos("```json\n[\"a\",\"b\"]\n```").unwrap();
        assert_eq!(
            todos,
            vec![
                ExtractedTodo {
                    text: "a".into(),
                    due: None
                },
                ExtractedTodo {
                    text: "b".into(),
                    due: None
                }
            ]
        );
    }

    #[test]
    fn parse_todos_reads_dated_objects() {
        let todos = parse_todos(
            r#"[{"text":"交季度报表","due":"2026-12-20"},{"text":"回复邮件","due":null}]"#,
        )
        .unwrap();
        assert_eq!(todos[0].text, "交季度报表");
        assert_eq!(todos[0].due.as_deref(), Some("2026-12-20"));
        assert_eq!(todos[1].due, None);
    }

    #[test]
    fn parse_todos_drops_impossible_dates() {
        // 2 月 30 日、13 月、空文本都不该变成一条待办。
        let todos = parse_todos(
            r#"[{"text":"甲","due":"2026-02-30"},{"text":"乙","due":"2026-13-01"},{"text":"  ","due":null}]"#,
        )
        .unwrap();
        assert_eq!(todos.len(), 2);
        assert_eq!(todos[0].due, None);
        assert_eq!(todos[1].due, None);
    }

    #[test]
    fn valid_due_accepts_real_dates_only() {
        assert_eq!(valid_due("2026-12-20").as_deref(), Some("2026-12-20"));
        assert!(valid_due("2024-02-29").is_some());
        assert!(valid_due("2026-02-29").is_none());
        assert!(valid_due("2026-1-2").is_none());
        assert!(valid_due("2026-00-10").is_none());
        assert!(valid_due("").is_none());
    }

    #[test]
    fn parse_classify_reads_kind_excerpt_and_reason() {
        let r = parse_classify(r#"{"kind":"secret","excerpt":false,"reason":"包含 API token"}"#)
            .unwrap();
        assert_eq!(r.kind, "secret");
        assert!(!r.excerpt);
        assert_eq!(r.reason, "包含 API token");
    }

    #[test]
    fn parse_classify_rejects_unknown_kind() {
        assert!(parse_classify(r#"{"kind":"image","excerpt":false}"#).is_none());
        assert!(parse_classify("not json").is_none());
    }

    #[test]
    fn parse_capture_reads_judgement_lines_and_tags() {
        let r = parse_capture(
            "```json\n{\"kind\":\"note\",\"excerpt\":true,\"reason\":\"外部资料\",\"summary\":[\"讲 Rust 所有权\",\"对比 GC\"],\"tags\":[\"Rust\",\"内存管理\"]}\n```",
        )
        .unwrap();
        assert_eq!(r.kind.as_deref(), Some("note"));
        assert!(r.excerpt);
        assert_eq!(r.reason, "外部资料");
        assert_eq!(r.summary, vec!["讲 Rust 所有权", "对比 GC"]);
        assert_eq!(r.tags, vec!["Rust", "内存管理"]);
    }

    #[test]
    fn parse_capture_caps_lines_and_cleans_tags() {
        // 空行丢掉、超出三条截断；标签去 `#`、忽略大小写去重、超长截断。
        let r = parse_capture(
            r##"{"kind":"note","summary":["一","  ","二","三","四"],"tags":["#采购","采购","","一个非常非常长的标签名称啊"]}"##,
        )
        .unwrap();
        assert_eq!(r.summary, vec!["一", "二", "三"]);
        assert_eq!(r.tags[0], "采购");
        assert_eq!(r.tags.len(), 2);
        assert_eq!(r.tags[1].chars().count(), BLURB_TAG_CHARS);
    }

    #[test]
    fn parse_capture_accepts_missing_fields_and_isolates_bad_kind() {
        let r = parse_capture(r#"{"kind":"note","tags":["甲"]}"#).unwrap();
        assert!(r.summary.is_empty());
        assert_eq!(r.tags, vec!["甲"]);
        let r = parse_capture(r#"{"kind":"image","summary":["保留摘要"],"tags":["甲"]}"#).unwrap();
        assert_eq!(r.kind, None);
        assert_eq!(r.summary, vec!["保留摘要"]);
        assert_eq!(r.tags, vec!["甲"]);
        assert!(parse_capture("not json").is_none());
    }

    #[test]
    fn capture_messages_carry_source_vocabulary_and_body() {
        let known = vec!["Rust".to_string(), "内存管理".to_string()];
        let messages = capture_messages(
            Some("标题"),
            Some("https://a.example/x"),
            "正文内容",
            &known,
        );
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "system");
        assert!(messages[0].content.plain_text().contains("优先原样复用"));
        let user = messages[1].content.plain_text();
        // 来源、词表与正文都要进用户消息，否则模型只能凭空猜标签。
        assert!(user.contains("来源标题：标题"));
        assert!(user.contains("来源链接：https://a.example/x"));
        assert!(user.contains("已有标签：\nRust、内存管理"));
        assert!(user.contains("正文：\n正文内容"));
    }

    #[test]
    fn capture_messages_skip_blank_source_and_empty_vocabulary() {
        // 没有来源的普通剪藏不该留下空字段；空词表也不该诱导模型硬复用。
        let messages = capture_messages(None, Some("  "), "只有正文", &[]);
        let user = messages[1].content.plain_text();
        assert!(!user.contains("来源标题"));
        assert!(!user.contains("来源链接"));
        assert!(!user.contains("已有标签"));
        assert!(user.contains("只有正文"));
    }

    #[test]
    fn messages_only_carry_a_sanitized_source_url() {
        let messages = capture_messages(
            Some("标题"),
            Some("https://user:pw@a.example/x?access_token=topsecret#frag"),
            "正文",
            &[],
        );
        let user = messages[1].content.plain_text();
        assert!(user.contains("来源链接：https://a.example/x"));
        assert!(!user.contains("topsecret"));
        assert!(!user.contains("access_token"));
        assert!(!user.contains("pw@"));

        let classify = classify_messages(
            Some("标题"),
            Some("https://a.example/y?token=hidden"),
            "正文",
        );
        let user = classify[1].content.plain_text();
        assert!(user.contains("来源链接：https://a.example/y"));
        assert!(!user.contains("hidden"));
    }
}
