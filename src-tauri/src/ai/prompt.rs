//! 整理与待办提取的提示词，以及从模型回复中提取 JSON 的容错解析。

use serde::{Deserialize, Serialize};

use super::client::ChatMessage;

/// 整理结果。字段缺失时按空值处理，避免模型少写字段导致整体解析失败。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrganizeResult {
    pub summary: String,
    pub keywords: Vec<String>,
    pub todos: Vec<String>,
}

fn display_title(title: Option<&str>) -> &str {
    title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("未命名")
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
        ChatMessage {
            role: "system".into(),
            content: system.into(),
        },
        ChatMessage {
            role: "user".into(),
            content: user,
        },
    ]
}

/// 提取待办：要求只输出 JSON 字符串数组。
pub fn todos_messages(title: Option<&str>, body: &str) -> Vec<ChatMessage> {
    let system = concat!(
        "你是待办提取助手。请从用户提供的便签中提取可执行的待办事项，",
        "输出一个 JSON 字符串数组，例如 [\"待办一\",\"待办二\"]；没有待办时输出 []。",
        "只输出 JSON，不要输出解释、前后缀或 Markdown 代码块。"
    );
    let user = format!("标题：{}\n\n正文：\n{}", display_title(title), body);
    vec![
        ChatMessage {
            role: "system".into(),
            content: system.into(),
        },
        ChatMessage {
            role: "user".into(),
            content: user,
        },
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
    serde_json::from_str(&json).ok()
}

/// 解析待办数组；不是合法 JSON 数组时返回 `None`。
pub fn parse_todos(reply: &str) -> Option<Vec<String>> {
    let json = extract_json_array(reply)?;
    serde_json::from_str(&json).ok()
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
    fn parse_todos_reads_arrays_in_code_fences() {
        let todos = parse_todos("```json\n[\"a\",\"b\"]\n```").unwrap();
        assert_eq!(todos, vec!["a", "b"]);
    }
}
