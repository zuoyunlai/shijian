//! 为 AI 请求组装便签上下文：按路径读取便签、应用保险箱规则、截断过长正文。

use crate::core::Core;

use super::client::ChatMessage;

/// 单条便签正文最多带入的字符数。
pub const MAX_NOTE_CHARS: usize = 6000;
/// 一次请求所有便签正文合计最多带入的字符数。
pub const MAX_TOTAL_CHARS: usize = 12000;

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

fn display_title(title: Option<&str>) -> &str {
    title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("未命名")
}

/// 中文系统提示：只依据提供的便签回答，不编造，不知道就说不知道。
pub fn system_message(bundle: &ContextBundle) -> ChatMessage {
    let mut content = String::from(
        "你是「拾笺」中的笔记助理。请只依据下面提供的便签内容回答用户的问题。\n\
         要求：\n\
         1. 只使用这些便签中的信息，不得编造或引入便签之外的事实。\n\
         2. 如果便签中没有能回答问题的信息，请直接说明你不知道。\n\
         3. 使用 Markdown 格式组织回答。\n",
    );
    content.push_str("\n以下是可用便签：\n");
    for note in &bundle.notes {
        content.push_str(&format!(
            "【{}】\n{}\n\n",
            display_title(note.title.as_deref()),
            note.body
        ));
    }
    content.push_str("只依据以上便签回答，不编造；不知道就说不知道。");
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
        let skipped = build_context(&core, &[rel.clone()], false);
        assert!(skipped.notes.is_empty());
        assert_eq!(skipped.skipped_encrypted, 1);
        let allowed = build_context(&core, &[rel], true);
        assert_eq!(allowed.notes[0].body, "secret body");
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
}
