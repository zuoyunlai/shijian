//! 为 AI 请求组装便签上下文：按路径读取便签、应用保险箱规则、截断过长正文。

use crate::core::Core;

use super::client::ChatMessage;
use super::display_title;

/// 单条便签正文最多带入的字符数。
pub const MAX_NOTE_CHARS: usize = 6000;
/// 一次请求所有便签正文合计最多带入的字符数。
pub const MAX_TOTAL_CHARS: usize = 12000;

/// 单次请求最多保留的历史消息数（不含系统提示）。
const MAX_HISTORY_MESSAGES: usize = 40;
/// 单次请求历史消息正文合计最多保留的字符数。
const MAX_HISTORY_CHARS: usize = 24_000;

/// Keeps the most recent turns within the history budget.
///
/// The transcript on screen is never shortened; only the request is. The latest
/// message is always kept even if it alone exceeds the budget, and a leading
/// assistant turn orphaned by the cut is dropped so the history starts cleanly
/// with a user message.
pub fn trim_history(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let mut kept: Vec<ChatMessage> = Vec::new();
    let mut chars = 0usize;
    for message in messages.into_iter().rev() {
        let len = message.content.chars().count();
        if !kept.is_empty()
            && (kept.len() >= MAX_HISTORY_MESSAGES || chars + len > MAX_HISTORY_CHARS)
        {
            break;
        }
        chars += len;
        kept.push(message);
    }
    kept.reverse();
    while kept.first().is_some_and(|message| message.role != "user") {
        kept.remove(0);
    }
    kept
}

/// 一条进入上下文的便签。
#[derive(Clone, Debug, PartialEq)]
pub struct NoteContext {
    pub rel_path: String,
    pub title: Option<String>,
    pub body: String,
}

/// `build_context` 的结果，同时携带被跳过/截断的统计，供命令层提示用户。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContextBundle {
    pub notes: Vec<NoteContext>,
    pub skipped_locked: usize,
    pub skipped_encrypted: usize,
    /// Unencrypted notes marked or classified as secrets: refused by default.
    pub skipped_secret: usize,
    pub truncated: bool,
}

/// 逐条读取 `rel_paths` 并组装上下文。读取失败的路径静默跳过；锁定便签与
/// （未显式允许时的）加密便签只计入统计。正文先按 [`MAX_NOTE_CHARS`] 截断，
/// 合计将要超过 [`MAX_TOTAL_CHARS`] 时停止追加并标记 `truncated`。
pub fn build_context(core: &Core, rel_paths: &[String], allow_encrypted: bool) -> ContextBundle {
    let mut bundle = ContextBundle::default();
    let mut total = 0usize;
    for rel in rel_paths {
        let Ok(rec) = core.get(rel) else {
            continue;
        };
        if rec.locked {
            bundle.skipped_locked += 1;
            continue;
        }
        if super::is_blocked_secret(&rec) {
            bundle.skipped_secret += 1;
            continue;
        }
        if rec.encrypted && !allow_encrypted {
            bundle.skipped_encrypted += 1;
            continue;
        }

        let body: String = {
            let mut chars = rec.body.chars();
            let taken: String = chars.by_ref().take(MAX_NOTE_CHARS).collect();
            if chars.next().is_some() {
                bundle.truncated = true;
            }
            taken
        };
        let len = body.chars().count();
        if total + len > MAX_TOTAL_CHARS {
            bundle.truncated = true;
            break;
        }
        total += len;
        bundle.notes.push(NoteContext {
            rel_path: rel.clone(),
            title: rec.note.source_title,
            body,
        });
    }
    bundle
}

/// 中文系统提示：只依据提供的便签回答，不编造，不知道就说不知道。
/// The system prompt for a chat turn.
///
/// `extend` lets the model go beyond the attached notes: the notes stay the
/// starting point, but it may add what it knows. It must then say which parts
/// are not from the notes — the whole point of grounding was to keep the user
/// from mistaking the model's knowledge for their own writing.
pub fn system_message(bundle: &ContextBundle, extend: bool) -> ChatMessage {
    // With no notes attached ("不附带") the grounding rules below would forbid
    // the model from using anything it knows and order it to say it does not
    // know — with an empty note list, that is every question. So the no-context
    // case gets a plain assistant prompt instead.
    if bundle.notes.is_empty() {
        return ChatMessage {
            role: "system".into(),
            content: "你是「拾笺」中的笔记助理。这次用户没有附带任何便签，\
                      请正常回答提出的问题。\
                      不要声称引用了便签内容，也不要假装看过用户的笔记。\
                      使用 Markdown 格式组织回答。"
                .into(),
        };
    }

    let mut content = if extend {
        String::from(
            "你是「拾笺」中的笔记助理。用户附上了几条便签作为起点。\n\
             要求：\n\
             1. 先依据便签内容作答；便签里没有的部分，你可以补充自己已有的知识。\n\
             2. 必须区分来源：凡不是便签里写的内容，明确标注“补充：”或类似措辞。\n\
             3. 不得编造便签里并不存在的内容，也不要把你的补充说成是便签原文。\n\
             4. 拿不准的地方直说，不要猜。\n\
             5. 使用 Markdown 格式组织回答。\n",
        )
    } else {
        String::from(
            "你是「拾笺」中的笔记助理。请只依据下面提供的便签内容回答用户的问题。\n\
             要求：\n\
             1. 只使用这些便签中的信息，不得编造或引入便签之外的事实。\n\
             2. 如果便签中没有能回答问题的信息，请直接说明你不知道。\n\
             3. 使用 Markdown 格式组织回答。\n",
        )
    };
    content.push_str("\n以下是可用便签：\n");
    for note in &bundle.notes {
        content.push_str(&format!(
            "【{}】\n{}\n\n",
            display_title(note.title.as_deref()),
            note.body
        ));
    }
    if extend {
        content.push_str("以上为便签原文。便签之外的补充请明确标注出来。");
    } else {
        content.push_str("只依据以上便签回答，不编造；不知道就说不知道。");
    }
    ChatMessage {
        role: "system".into(),
        content,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Core;

    fn core_with_note(body: &str) -> (tempfile::TempDir, Core, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
        let rec = core.create(Some(body.into()), None).unwrap();
        (dir, core, rec.rel_path)
    }

    #[test]
    fn no_context_gets_a_plain_assistant_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
        // "不附带": nothing is attached, so the answer may not be grounded.
        let empty = build_context(&core, &[], false);
        assert!(empty.notes.is_empty());
        let message = system_message(&empty, false);
        assert!(message.content.contains("没有附带任何便签"));
        // The grounding rules must not leak into the no-context case: they
        // would forbid every answer that is not in the (empty) note list.
        assert!(!message.content.contains("只依据"));
        assert!(!message.content.contains("以下是可用便签"));
    }

    #[test]
    fn extend_keeps_the_notes_but_allows_own_knowledge() {
        let (_d, core, rel) = core_with_note("会议记录：下周上线");
        let bundle = build_context(&core, &[rel], false);
        let strict = system_message(&bundle, false);
        let loose = system_message(&bundle, true);

        // Both still carry the note itself.
        assert!(strict.content.contains("会议记录：下周上线"));
        assert!(loose.content.contains("会议记录：下周上线"));
        // Only the loose prompt lets the model add what it knows...
        assert!(loose.content.contains("补充自己已有的知识"));
        assert!(!strict.content.contains("补充自己已有的知识"));
        // ...and it has to say which parts are not from the notes.
        assert!(loose.content.contains("明确标注"));
        // Neither may invent note content.
        assert!(loose.content.contains("不得编造"));
        assert!(strict.content.contains("不得编造"));
    }

    #[test]
    fn attached_notes_keep_the_grounding_rules() {
        let (_d, core, rel) = core_with_note("今天开会说了三件事");
        let bundle = build_context(&core, &[rel], false);
        let message = system_message(&bundle, false);
        assert!(message.content.contains("只依据"));
        assert!(message.content.contains("今天开会说了三件事"));
    }

    #[test]
    fn plain_note_is_included_and_truncated() {
        let (_d, core, rel) = core_with_note(&"x".repeat(MAX_NOTE_CHARS + 100));
        let bundle = build_context(&core, &[rel], false);
        assert_eq!(bundle.notes.len(), 1);
        assert_eq!(bundle.notes[0].body.chars().count(), MAX_NOTE_CHARS);
        assert!(bundle.truncated);
    }

    #[test]
    fn locked_encrypted_notes_are_skipped() {
        let (_d, mut core, rel) = core_with_note("top secret");
        core.vault.configure("pw").unwrap();
        core.encrypt_note(&rel).unwrap();
        core.vault.lock();
        let bundle = build_context(&core, &[rel], true);
        assert!(bundle.notes.is_empty());
        assert_eq!(bundle.skipped_locked, 1);
    }

    #[test]
    fn encrypted_notes_need_explicit_all_spec_allowance() {
        let (_d, mut core, rel) = core_with_note("secret body");
        core.vault.configure("pw").unwrap();
        core.encrypt_note(&rel).unwrap();
        let skipped = build_context(&core, std::slice::from_ref(&rel), false);
        assert!(skipped.notes.is_empty());
        assert_eq!(skipped.skipped_encrypted, 1);
        let allowed = build_context(&core, &[rel], true);
        assert_eq!(allowed.notes[0].body, "secret body");
    }

    #[test]
    fn unencrypted_secret_notes_are_never_sent() {
        let (_d, core, rel) = core_with_note("ghp_abcdefghijklmnopqrstuvwx1234567890");
        let bundle = build_context(&core, std::slice::from_ref(&rel), true);
        assert!(bundle.notes.is_empty());
        assert_eq!(bundle.skipped_secret, 1);
        let bundle = build_context(&core, &[rel], false);
        assert!(bundle.notes.is_empty());
        assert_eq!(bundle.skipped_secret, 1);
    }

    #[test]
    fn total_context_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::open(dir.path(), &dir.path().join("index.sqlite")).unwrap();
        let mut paths = Vec::new();
        for _ in 0..3 {
            let rec = core.create(Some("x".repeat(5000)), None).unwrap();
            paths.push(rec.rel_path);
        }
        let bundle = build_context(&core, &paths, false);
        let total: usize = bundle.notes.iter().map(|n| n.body.chars().count()).sum();
        assert!(total <= MAX_TOTAL_CHARS);
        assert!(bundle.truncated);
    }

    fn message(role: &str, content: String) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content,
        }
    }

    #[test]
    fn trim_history_keeps_the_recent_turns() {
        let messages: Vec<ChatMessage> = (0..100)
            .map(|index| message("user", format!("m{index}")))
            .collect();
        let trimmed = trim_history(messages);
        assert_eq!(trimmed.len(), MAX_HISTORY_MESSAGES);
        assert_eq!(trimmed.last().unwrap().content, "m99");
        assert_eq!(trimmed.first().unwrap().content, "m60");
    }

    #[test]
    fn trim_history_drops_an_orphaned_assistant_prefix() {
        let trimmed = trim_history(vec![
            message("assistant", "answer".into()),
            message("user", "question".into()),
        ]);
        assert_eq!(trimmed.len(), 1);
        assert_eq!(trimmed[0].role, "user");
    }

    #[test]
    fn trim_history_caps_chars_but_keeps_the_latest_message() {
        let messages = vec![
            message("user", "a".repeat(10_000)),
            message("assistant", "b".repeat(10_000)),
            message("user", "c".repeat(10_000)),
        ];
        let trimmed = trim_history(messages);
        let total: usize = trimmed.iter().map(|m| m.content.len()).sum();
        assert!(total <= MAX_HISTORY_CHARS);
        assert_eq!(trimmed.last().unwrap().content, "c".repeat(10_000));

        let huge = trim_history(vec![message("user", "z".repeat(30_000))]);
        assert_eq!(huge.len(), 1);
        assert_eq!(huge[0].content.len(), 30_000);
    }
}
