//! 操作审计台账：谁在什么时候动了哪条便签。
//!
//! **只记元信息**：时间、动作、对象标识、来源。不记正文、不记标题、不记
//! 密钥值、不记用户输入的任何一句话。理由很直接——这份台账本身会成为一份
//! 「谁在什么时候读了什么」的索引，记了正文就等于造了第二份便签库，而且
//! 它不会跟着保险箱一起加密。
//!
//! 落盘位置是**配置目录**（`%APPDATA%/suishouji/audit.jsonl`），不是数据
//! 目录：数据目录会跟着用户的网盘同步，而审计台账记着便签 id，同步出去
//! 就是一份不必要的暴露面。
//!
//! 写入失败从不打断主流程：审计是辅助信息，不是业务数据。写不进去就少一条
//! 记录，而不是让用户的操作失败。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 一条审计记录。
///
/// 字段刻意保持贫瘠：多一个字段就多一处可能泄露内容的地方。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    /// 本地时间（RFC 3339）。
    pub at: String,
    /// 动作：`vault.unlock` / `vault.lock` / `secret.reveal` / `note.copy` /
    /// `ai.chat` / `agent.approve` / `agent.deny`。
    pub action: String,
    /// 对象标识：便签 id、别名或模型名。**不是路径、不是标题**。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// 台账最多留多少条。
///
/// 环形：写满就丢掉最旧的。审计台账的价值在「最近发生了什么」，一份无限
/// 增长的文件既占地方，又会让打开它变得没意义。
const MAX_ENTRIES: usize = 500;

/// 台账文件路径。
pub fn audit_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("suishouji")
        .join("audit.jsonl")
}

/// 记一条。
///
/// 写失败不返回错误：审计是辅助信息，写不进去就少一条记录，而不是让
/// 用户的操作失败。
pub fn record(action: &str, target: Option<&str>) {
    let entry = AuditEntry {
        at: now_rfc3339(),
        action: action.to_owned(),
        target: target.map(str::to_owned),
    };
    let _ = append(&entry);
}

/// 本地时间（RFC 3339）。
///
/// 审计不依赖核心模块：它必须在核心不可用时也能记一笔（比如保险箱锁定的
/// 那一刻）。
fn now_rfc3339() -> String {
    jiff::Timestamp::now().to_string()
}

/// 读回最近的记录，新的在前。
pub fn list(limit: usize) -> Vec<AuditEntry> {
    let Ok(text) = std::fs::read_to_string(audit_path()) else {
        return Vec::new();
    };
    let mut entries: Vec<AuditEntry> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<AuditEntry>(line).ok())
        .collect();
    // 文件里是按时间追加的（旧的在前），展示时新的在前。
    entries.reverse();
    entries.truncate(limit);
    entries
}

/// 清空台账。
pub fn clear() -> Result<(), String> {
    let path = audit_path();
    if !path.exists() {
        return Ok(());
    }
    std::fs::write(&path, b"")
        .map_err(|err| format!("清空审计台账失败 / cannot clear the audit log: {err}"))
}

/// 追加一条，并把台账裁到上限。
fn append(entry: &AuditEntry) -> Result<(), String> {
    append_to(&audit_path(), entry)
}

/// 追加一条到指定文件，并把台账裁到上限。
fn append_to(path: &Path, entry: &AuditEntry) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("创建配置目录失败 / cannot create the config dir: {err}"))?;
    }
    let Ok(line) = serde_json::to_string(entry) else {
        return Ok(());
    };
    let mut existing = std::fs::read_to_string(path).unwrap_or_default();
    existing.push_str(&line);
    existing.push('\n');

    // 环形裁剪：按行数，超出的最旧的丢掉。
    let lines: Vec<&str> = existing.lines().collect();
    if lines.len() > MAX_ENTRIES {
        let kept = &lines[lines.len() - MAX_ENTRIES..];
        existing = kept
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>();
    }
    std::fs::write(path, existing.as_bytes())
        .map_err(|err| format!("写审计台账失败 / cannot write the audit log: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(index: usize) -> AuditEntry {
        AuditEntry {
            at: "2026-12-29T10:00:00+08:00".into(),
            action: "note.copy".into(),
            target: Some(format!("n{index}")),
        }
    }

    #[test]
    fn an_entry_carries_only_metadata() {
        let entry = AuditEntry {
            at: "2026-12-29T10:00:00+08:00".into(),
            action: "secret.reveal".into(),
            target: Some("01ABC".into()),
        };
        let json = serde_json::to_value(&entry).unwrap();
        // 字段只有三个：时间、动作、对象。正文没有地方可放。
        assert_eq!(json.as_object().unwrap().len(), 3);
        assert_eq!(json["action"], "secret.reveal");
        assert_eq!(json["target"], "01ABC");
    }

    #[test]
    fn entries_are_appended_and_read_back_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        for index in 0..3 {
            append_to(&path, &entry(index)).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let entries: Vec<AuditEntry> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(entries.len(), 3);
        // 文件里旧的在前。
        assert_eq!(entries[2].target.as_deref(), Some("n2"));
    }

    #[test]
    fn the_log_is_capped_so_it_cannot_grow_without_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        for index in 0..(MAX_ENTRIES + 20) {
            append_to(&path, &entry(index)).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), MAX_ENTRIES, "the log must stay bounded");
        // 留下的是最新的那些：最旧的一条被丢掉。
        let first: AuditEntry = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first.target.as_deref(), Some("n20"));
        let last: AuditEntry = serde_json::from_str(lines[MAX_ENTRIES - 1]).unwrap();
        assert_eq!(
            last.target.as_deref(),
            Some(format!("n{}", MAX_ENTRIES + 19).as_str())
        );
    }

    #[test]
    fn an_entry_has_no_room_for_content() {
        // 这是本模块最重要的性质：台账记的是「谁在什么时候动了什么」，
        // 不是「动了什么内容」。字段只有三个，任何多出来的字段都是泄露面。
        let entry = AuditEntry {
            at: "2026-12-29T10:00:00+08:00".into(),
            action: "ai.chat".into(),
            target: Some("deepseek|deepseek-chat|notes=2|web=false|rag=false".into()),
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(!json.contains("body"));
        assert!(!json.contains("content"));
        assert!(!json.contains("text"));
        // 三段式之外没有别的内容：只有三个键。
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 3);
    }
}
