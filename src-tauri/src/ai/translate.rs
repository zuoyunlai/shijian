//! 逐段双语翻译的纯函数：删除旧译文块、按段切分、合并译文、语言检测、
//! 提示词与回复解析。
//!
//! 译文块的格式是在每个可翻译段落后追加一个引用块：首行 `> 译文：…`，
//! 续行 `> …`。围栏代码块（以三个反引号开头）原样保留，既不发送也不装饰；
//! Markdown 标题行与引用块同样跳过——它们是版面结构，不是要读的正文。

use super::client::ChatMessage;
use super::prompt::extract_json_array;

/// 正文中的一个段落：需要翻译的文本，或原样保留的围栏代码块。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Opaque(String),
}

/// 译文引用块的起始标记。
const TRANSLATION_MARKER: &str = "> 译文：";

/// Markdown 标题行：一到六个 `#`，其后必须是空白或行尾（`#话题` 不是标题）。
fn is_heading(line: &str) -> bool {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|ch| *ch == '#').count();
    if !(1..=6).contains(&hashes) {
        return false;
    }
    // `#` 是 ASCII，按字节切安全。
    trimmed[hashes..]
        .chars()
        .next()
        .is_none_or(char::is_whitespace)
}

/// 引用块行（`>` 开头）。
fn is_quote(line: &str) -> bool {
    line.trim_start().starts_with('>')
}

/// 删除所有 `> 译文：…` 引用块及其续行，并吞掉紧随其后的一个空行。
pub fn strip_translations(body: &str) -> String {
    let lines: Vec<&str> = body.split('\n').collect();
    let mut kept: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim_start().starts_with(TRANSLATION_MARKER) {
            // 丢弃标记行与整段引用（连续的 `>` 行）。
            i += 1;
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                i += 1;
            }
            // 然后吞掉翻译块后紧随的一个空行。
            if i < lines.len() && lines[i].trim().is_empty() {
                i += 1;
            }
            continue;
        }
        kept.push(lines[i]);
        i += 1;
    }
    kept.join("\n")
}

/// 用连续空行切分正文；空段丢弃。围栏代码块作为整体保留为 [`Segment::Opaque`]，
/// 即使块内含有空行也不会被切开。
pub fn split_segments(body: &str) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut in_fence = false;

    let mut push = |lines: &mut Vec<&str>, in_fence: bool| {
        if lines.is_empty() {
            return;
        }
        let text = lines.join("\n");
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let segment = if in_fence || trimmed.starts_with("```") {
            Segment::Opaque(trimmed.to_string())
        } else if lines.iter().all(|line| {
            let text = line.trim();
            text.is_empty() || is_heading(text) || is_quote(text)
        }) {
            // 整段都是标题或引用：版面结构，翻它只会把 `## AI 摘要` 变成
            // `> 译文：## AI Summary`，把结构读成内容。
            Segment::Opaque(trimmed.to_string())
        } else {
            Segment::Text(trimmed.to_string())
        };
        segments.push(segment);
    };

    for line in body.split('\n') {
        let fence_line = line.trim_start().starts_with("```");
        if !in_fence && !fence_line && line.trim().is_empty() {
            push(&mut current, in_fence);
            current.clear();
            continue;
        }
        current.push(line);
        if fence_line {
            in_fence = !in_fence;
        }
    }
    push(&mut current, in_fence);
    segments
}

/// 只取需要翻译的段落文本，保持原有顺序。
pub fn translatable(segments: &[Segment]) -> Vec<String> {
    segments
        .iter()
        .filter_map(|segment| match segment {
            Segment::Text(text) => Some(text.clone()),
            Segment::Opaque(_) => None,
        })
        .collect()
}

/// 把一个译文渲染成引用块：首行 `> 译文：…`，续行 `> …`，空行写 `>`。
fn quote_block(translation: &str) -> String {
    let mut block = String::new();
    for (index, line) in translation.split('\n').enumerate() {
        if index > 0 {
            block.push('\n');
        }
        if index == 0 {
            block.push_str(TRANSLATION_MARKER);
            block.push_str(line);
        } else if line.is_empty() {
            block.push('>');
        } else {
            block.push_str("> ");
            block.push_str(line);
        }
    }
    block
}

/// 按原段落顺序输出正文；`Text` 段后追加译文引用块，`Opaque` 段原样输出。
/// 译文数量与 `Text` 段数量不一致时返回 `Err`，绝不部分写入。
pub fn merge_translations(segments: &[Segment], translations: &[String]) -> Result<String, String> {
    let expected = translatable(segments).len();
    if translations.len() != expected {
        return Err(format!(
            "翻译结果段落数不一致：期望 {expected} 段，实际 {} 段",
            translations.len()
        ));
    }

    let mut blocks: Vec<String> = Vec::with_capacity(segments.len());
    let mut cursor = 0;
    for segment in segments {
        match segment {
            Segment::Text(text) => {
                let translation = &translations[cursor];
                cursor += 1;
                blocks.push(format!("{text}\n\n{}", quote_block(translation)));
            }
            Segment::Opaque(text) => blocks.push(text.clone()),
        }
    }
    Ok(blocks.join("\n\n"))
}

/// CJK 字符（汉字、假名、谚文）判定，用于粗略的语言检测。
fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3040..=0x30FF   // 平假名 / 片假名
        | 0x3400..=0x4DBF // 扩展 A
        | 0x4E00..=0x9FFF // 基本汉字
        | 0xAC00..=0xD7AF // 谚文音节
        | 0xF900..=0xFAFF // 兼容汉字
    )
}

/// CJK 字符多于拉丁字母时目标为 `en`，否则为 `zh`。
pub fn detect_target(body: &str) -> &'static str {
    let mut cjk = 0usize;
    let mut latin = 0usize;
    for ch in body.chars() {
        if is_cjk(ch) {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    if cjk > latin { "en" } else { "zh" }
}

fn target_language(target: &str) -> &'static str {
    if target == "en" { "英文" } else { "中文" }
}

/// 构造翻译请求：system 说明规则，user 是 `{"segments":[…]}` 的 JSON。
pub fn translate_messages(target: &str, segments: &[String]) -> Vec<ChatMessage> {
    let system = format!(
        concat!(
            "你是翻译助手。请把每个段落翻译成{}，保持原有顺序与段落数量，",
            "保留 Markdown 结构，不翻译代码块与 URL。",
            "只输出一个 JSON 字符串数组，数组长度必须与输入段落数相同；",
            "不要输出解释、前后缀或 Markdown 代码块。"
        ),
        target_language(target)
    );
    let user = serde_json::json!({ "segments": segments }).to_string();
    vec![
        ChatMessage {
            role: "system".into(),
            content: system,
        },
        ChatMessage {
            role: "user".into(),
            content: user,
        },
    ]
}

/// 解析模型回复中的 JSON 字符串数组；长度必须等于 `expected`。
pub fn parse_translations(reply: &str, expected: usize) -> Option<Vec<String>> {
    let json = extract_json_array(reply)?;
    let translations: Vec<String> = serde_json::from_str(&json).ok()?;
    (translations.len() == expected).then_some(translations)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_removes_previous_translation_blocks() {
        let body = "段落一\n\n> 译文：Paragraph one\n> continued\n\n段落二";
        assert_eq!(strip_translations(body), "段落一\n\n段落二");
    }

    #[test]
    fn split_and_merge_interleaves_text_but_not_code() {
        let body = "第一段\n\n```rust\nfn main() {}\n```\n\n第二段";
        let segments = split_segments(body);
        assert_eq!(translatable(&segments), vec!["第一段", "第二段"]);
        let merged =
            merge_translations(&segments, &["Paragraph 1".into(), "Paragraph 2".into()]).unwrap();
        assert!(merged.contains("第一段\n\n> 译文：Paragraph 1"));
        assert!(merged.contains("```rust\nfn main() {}\n```"));
        assert!(merged.contains("第二段\n\n> 译文：Paragraph 2"));
    }

    #[test]
    fn merge_rejects_a_count_mismatch() {
        let segments = split_segments("一\n\n二");
        assert!(merge_translations(&segments, &["one".into()]).is_err());
    }

    #[test]
    fn headings_and_quotes_are_layout_not_prose() {
        let body = "## AI 摘要\n\n黄仁勋接受国会质询。\n\n> 引用的一段原文\n\n### 小结";
        let segments = split_segments(body);
        // Only the actual paragraph is offered for translation.
        assert_eq!(translatable(&segments), vec!["黄仁勋接受国会质询。"]);

        let merged = merge_translations(&segments, &["Jensen Huang testified.".into()]).unwrap();
        // The heading keeps its text; no `> 译文：` block is appended to it.
        assert!(merged.contains("## AI 摘要"));
        assert!(!merged.contains("> 译文：## "));
        assert!(merged.contains("> 译文：Jensen Huang testified."));
    }

    #[test]
    fn a_hashtag_line_is_still_prose() {
        // `#话题` is a tag, not an ATX heading, so it must still be translated.
        let segments = split_segments("#梁杰财遇害案震动中美舆论# 这是让人愤怒的悲剧。");
        assert_eq!(segments.len(), 1);
        assert!(matches!(segments[0], Segment::Text(_)));
    }

    #[test]
    fn mixed_heading_and_prose_segment_is_translated() {
        // A heading glued to a paragraph (no blank line) is one segment; it has
        // prose in it, so it must not be skipped wholesale.
        let segments = split_segments("## 小标题\n正文第一句。");
        assert_eq!(translatable(&segments).len(), 1);
    }

    #[test]
    fn detect_target_picks_the_other_language() {
        assert_eq!(detect_target("这是一段中文内容"), "en");
        assert_eq!(detect_target("This is English text"), "zh");
    }

    #[test]
    fn parse_translations_requires_the_expected_count() {
        assert_eq!(
            parse_translations(r#"["a","b"]"#, 2).unwrap(),
            vec!["a", "b"]
        );
        assert!(parse_translations(r#"["a"]"#, 2).is_none());
    }
}
