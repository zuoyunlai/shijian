//! External write inbox (`<dataRoot>/inbox/`).
//!
//! External tools should not have to know the note format. They drop a plain
//! text or Markdown file into `inbox/`, and this module turns it into a normal
//! note under `notes/`. The rules are deliberately conservative:
//!
//! - a file that still looks like it is being written is left alone;
//! - a file that cannot be parsed is left in `inbox/` with a reason, never
//!   deleted;
//! - an existing note is never overwritten; a colliding id gets a fresh ULID;
//! - a handled file moves to the hidden `.inbox-archive/` directory, so a
//!   repeat scan cannot create a second copy;
//! - only plaintext is accepted. A file that claims to be encrypted, or whose
//!   body looks like key material, is rejected instead of silently stored.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::*;
use crate::classify::Category;
use crate::note::parse;

/// How long an inbox file must have been untouched before it is considered
/// complete. Cloud clients, editors and scripts often create the file first and
/// write the bytes afterwards; parsing that intermediate state would either
/// fail or, worse, import a truncated body.
pub const INBOX_STABLE_AGE: Duration = Duration::from_secs(2);

/// `sourceApp` written on notes that came from the inbox and did not name an
/// app themselves.
pub const INBOX_SOURCE_APP: &str = "外部写入";

/// `sourceApp` written on notes captured through the LAN page.
pub const LAN_SOURCE_APP: &str = "手机网页";

/// What one capture from the phone turned into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanCapture {
    Created {
        rel_path: String,
    },
    /// The same text is already in the library, from the page or the inbox.
    Duplicate {
        rel_path: String,
    },
}

/// One inbox file that was not imported, with a reason a human can act on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxIssue {
    /// File name inside `inbox/` (never an absolute path).
    pub file: String,
    pub reason: String,
}

/// Outcome of one inbox sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxImportReport {
    /// Notes created this round.
    pub imported: usize,
    /// Files recognised as an earlier import of the same source file.
    pub duplicates: usize,
    /// Files that are probably still being written; a later sweep retries.
    pub deferred: usize,
    /// Files left in `inbox/` because they cannot be imported safely.
    pub issues: Vec<InboxIssue>,
}

/// One file's result inside a sweep.
enum FileOutcome {
    /// Imported, with the path of the note that was created.
    Imported(String),
    Duplicate,
    Deferred,
    Rejected(String),
}

impl Core {
    /// Imports every stable file in `<dataRoot>/inbox/`.
    ///
    /// `stable_after` is the age a file must reach before it is read. Tests and
    /// the manual command can pass [`Duration::ZERO`]; the startup scan and the
    /// watcher use [`INBOX_STABLE_AGE`].
    pub fn import_inbox(&mut self, stable_after: Duration) -> InboxImportReport {
        let mut report = InboxImportReport::default();
        if !self.store.notes_dir_readable() {
            report.issues.push(InboxIssue {
                file: "inbox".into(),
                reason: "便签目录暂时无法读取，稍后再导入（文件仍留在 inbox）".into(),
            });
            return report;
        }

        let inbox = self.store.inbox_dir();
        let entries = match std::fs::read_dir(&inbox) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return report,
            Err(err) => {
                report.issues.push(InboxIssue {
                    file: "inbox".into(),
                    reason: format!("无法读取收件目录：{err}"),
                });
                return report;
            }
        };

        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && is_inbox_candidate(path))
            .collect();
        files.sort();
        if files.is_empty() {
            // Nothing to import: do not read and parse the whole library just
            // to discover that there is no identity to check yet.
            return report;
        }

        let now = SystemTime::now();
        // Stability is a per-file condition. Check it BEFORE loading the
        // library: a file still being written (the common case for watcher
        // retries and phone captures) must not force a full parse of every
        // note on each debounce tick.
        let mut stable_files: Vec<PathBuf> = Vec::new();
        for path in files {
            match std::fs::metadata(&path) {
                Ok(metadata) => {
                    let too_fresh = metadata.modified().ok().is_some_and(|modified| {
                        now.duration_since(modified).unwrap_or(Duration::ZERO) < stable_after
                    });
                    if too_fresh {
                        report.deferred += 1;
                    } else {
                        stable_files.push(path);
                    }
                }
                Err(err) => report.issues.push(InboxIssue {
                    file: file_label(&path),
                    reason: format!("无法读取文件信息：{err}"),
                }),
            }
        }
        if stable_files.is_empty() {
            return report;
        }

        // Existing identities and import keys are collected once. A sweep may
        // import several files, so the sets grow as we go and a collision
        // inside the same batch is handled the same way as one with an older
        // note.
        let (loaded, _) = self.store.load_all();
        let mut used_ids: HashSet<String> = loaded
            .iter()
            .map(|file| file.note.id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let mut used_keys: HashSet<String> = loaded
            .iter()
            .filter_map(|file| file.note.import_key.clone())
            .collect();

        for path in stable_files {
            let outcome =
                self.import_inbox_file(&path, stable_after, now, &mut used_ids, &mut used_keys);
            match outcome {
                FileOutcome::Imported(_) => {
                    report.imported += 1;
                    self.archive_inbox_file(&path, &mut report);
                }
                FileOutcome::Duplicate => {
                    report.duplicates += 1;
                    self.archive_inbox_file(&path, &mut report);
                }
                FileOutcome::Deferred => report.deferred += 1,
                FileOutcome::Rejected(reason) => report.issues.push(InboxIssue {
                    file: file_label(&path),
                    reason,
                }),
            }
        }

        report
    }

    /// Converts one file. The caller owns archiving, so a rejected file stays
    /// exactly where the user put it.
    fn import_inbox_file(
        &mut self,
        path: &Path,
        stable_after: Duration,
        now: SystemTime,
        used_ids: &mut HashSet<String>,
        used_keys: &mut HashSet<String>,
    ) -> FileOutcome {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(err) => return FileOutcome::Rejected(format!("无法读取文件信息：{err}")),
        };
        if !metadata.is_file() {
            return FileOutcome::Rejected("不是普通文件".into());
        }
        if let Ok(modified) = metadata.modified()
            && now.duration_since(modified).unwrap_or(Duration::ZERO) < stable_after
        {
            return FileOutcome::Deferred;
        }

        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) => return FileOutcome::Rejected(format!("读取文件失败：{err}")),
        };
        if bytes.is_empty() {
            return FileOutcome::Rejected("文件为空".into());
        }
        let raw = match String::from_utf8(bytes) {
            Ok(raw) => raw,
            Err(_) => return FileOutcome::Rejected("不是 UTF-8 文本".into()),
        };

        let (mut note, body) = match parse_external_note(&raw) {
            Ok(parsed) => parsed,
            Err(reason) => return FileOutcome::Rejected(reason),
        };
        if note.encrypted || note.crypto.is_some() {
            return FileOutcome::Rejected(
                "文件声称是加密便签；外部写入只接受明文，加密只能在应用内完成".into(),
            );
        }
        if matches!(classify(&body), Category::Secret) {
            return FileOutcome::Rejected(
                "正文看起来包含密钥类内容；外部写入只允许明文便签，请先在应用内创建并加密".into(),
            );
        }

        let some_file = file_label(path);
        let import_key = format!("inbox:{some_file}|{}", content_hash(&body));
        if used_keys.contains(&import_key) {
            return FileOutcome::Duplicate;
        }

        // Missing times fall back to the file's own mtime, which is the only
        // clue an external writer leaves about when the note was made.
        let file_time = metadata
            .modified()
            .ok()
            .map(time::rfc3339_from_system_time)
            .unwrap_or_else(time::now_rfc3339);
        let created = blank_to_none(&note.created).unwrap_or_else(|| file_time.clone());
        let updated = blank_to_none(&note.updated).unwrap_or_else(|| file_time.clone());

        let source_id = note.id.trim().to_owned();
        let mut id = if source_id.is_empty() {
            fresh_id(used_ids, &self.store)
        } else if is_safe_id(&source_id) {
            source_id
        } else {
            return FileOutcome::Rejected(
                "id 不是安全的单层目录名（仅限 ASCII 字母数字、_、-，不超过 64 字符）".into(),
            );
        };
        // The store never overwrites an existing note. A duplicate identity is
        // given a fresh ULID instead: the incoming file is still imported, but
        // the old note keeps its exact bytes.
        if used_ids.contains(&id) || note_file_exists(&self.store, &id) {
            id = fresh_id(used_ids, &self.store);
        }

        note.id = id.clone();
        note.created = created;
        note.updated = updated;
        note.body = body;
        note.encrypted = false;
        note.crypto = None;
        note.import_key = Some(import_key.clone());
        if note
            .source_app
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
        {
            note.source_app = Some(INBOX_SOURCE_APP.into());
        }

        let stamp = note
            .created
            .parse::<jiff::Timestamp>()
            .unwrap_or_else(|_| jiff::Timestamp::now());
        let rel_path =
            self.allocate_note_path(&id, &note.body, note.source_title.as_deref(), stamp);
        if let Err(err) = self.store.save(&rel_path, &note) {
            return FileOutcome::Rejected(format!("写入便签失败：{err}"));
        }
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        used_ids.insert(id);
        used_keys.insert(import_key);
        FileOutcome::Imported(rel_path)
    }

    /// Moves a handled file out of `inbox/`. A failure is reported but does not
    /// undo the note: the next sweep sees the import key and archives it then.
    fn archive_inbox_file(&mut self, path: &Path, report: &mut InboxImportReport) {
        match self.store.archive_inbox_file(path) {
            Ok(archived) => {
                // 先改名再记录原路径：改名后原路径已不存在，canonical_or_self 保留
                // 原始形式（C:\...），与 watcher 删除事件对同一不存在路径的归一化结果
                // 一致。若在改名前（文件仍存在时）记录，会得到 \\?\C:\...，与删除事件
                // 的 C:\... 不相等，is_self_write 判 false，Windows 上每次导入都触发
                // 全量 rebuild_index。
                self.record_write(path.to_path_buf());
                self.record_write(archived);
            }
            Err(err) => report.issues.push(InboxIssue {
                file: file_label(path),
                reason: format!("便签已导入，但原文件归档失败：{err}"),
            }),
        }
    }

    /// Turns one plaintext capture from the LAN page into a note.
    ///
    /// The page does **not** get its own write path: the text is written into
    /// `inbox/` under a name derived from its content hash and handed to
    /// [`Core::import_inbox_file`], the same function that handles a file a
    /// script dropped there. Identity, indexing, the "never overwrite" rule and
    /// duplicate detection are therefore shared by construction.
    ///
    /// The two rejections mirror the inbox contract exactly — a claim of
    /// encryption, and a body that looks like key material — because the page
    /// is an untrusted writer on a shared network.
    pub fn import_lan_capture(&mut self, text: &str) -> Result<LanCapture, String> {
        let normalized = text.replace("\r\n", "\n");
        let body = normalized.trim_end();
        if body.trim().is_empty() {
            return Err("正文为空 / empty note".into());
        }
        if claims_encryption(body) {
            return Err(
                "这段内容声称是加密便签；手机页面只收普通明文 / this claims to be encrypted; the page only accepts plain text"
                    .into(),
            );
        }
        if matches!(classify(body), Category::Secret) {
            return Err(
                "正文看起来包含密钥类内容；手机页面只收普通便签，加密请回桌面端 / this looks like key material; create and encrypt it on the desktop"
                    .into(),
            );
        }

        let hash = content_hash(body);
        // Same text, same file name: a repeat send is the inbox rule's
        // "same file + same content" case, so it is recognised as a duplicate
        // even after the first copy was archived.
        let file_name = format!("phone-{hash}.md");
        let import_key = format!("inbox:{file_name}|{hash}");
        let hash_suffix = format!("|{hash}");

        let (loaded, _) = self.store.load_all();
        let mut used_ids: HashSet<String> = loaded
            .iter()
            .map(|file| file.note.id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let mut used_keys: HashSet<String> = loaded
            .iter()
            .filter_map(|file| file.note.import_key.clone())
            .collect();

        // A copy that arrived through `inbox/` under a name somebody else chose
        // has a different file name but the same content hash; matching the
        // suffix keeps one piece of text from becoming two notes just because
        // it came in through both doors.
        if let Some(existing) = loaded.iter().find(|file| {
            file.note
                .import_key
                .as_deref()
                .is_some_and(|key| key == import_key || key.ends_with(&hash_suffix))
        }) {
            return Ok(LanCapture::Duplicate {
                rel_path: existing.rel_path.clone(),
            });
        }

        let inbox = self.store.inbox_dir();
        std::fs::create_dir_all(&inbox)
            .map_err(|err| format!("无法创建 inbox 目录 / cannot create inbox: {err}"))?;
        let path = inbox.join(&file_name);
        // Front matter is how the note says where it came from; the body follows
        // verbatim, so Markdown the user typed on the phone survives intact.
        let content = format!("---\nsourceApp: {LAN_SOURCE_APP}\n---\n\n{body}\n");
        if let Err(err) = std::fs::write(&path, content) {
            return Err(format!("写入 inbox 失败 / cannot write to inbox: {err}"));
        }

        let outcome = self.import_inbox_file(
            &path,
            Duration::ZERO,
            SystemTime::now(),
            &mut used_ids,
            &mut used_keys,
        );
        match outcome {
            FileOutcome::Imported(rel_path) => {
                // Archive it like any other handled inbox file: the hidden copy
                // is what keeps a later sweep from importing it again.
                self.record_write(path.clone());
                if let Ok(archived) = self.store.archive_inbox_file(&path) {
                    self.record_write(archived);
                }
                Ok(LanCapture::Created { rel_path })
            }
            FileOutcome::Duplicate => {
                // Unreachable through the page (the pre-check above runs first),
                // but a sweep that raced this call must still report "already
                // there" rather than an error.
                let rel_path = loaded
                    .iter()
                    .find(|file| file.note.import_key.as_deref() == Some(import_key.as_str()))
                    .map(|file| file.rel_path.clone())
                    .unwrap_or_default();
                let _ = std::fs::remove_file(&path);
                Ok(LanCapture::Duplicate { rel_path })
            }
            FileOutcome::Rejected(reason) => {
                // The file is ours, not the user's: leaving it behind would show
                // up as an inbox issue forever.
                let _ = std::fs::remove_file(&path);
                Err(reason)
            }
            FileOutcome::Deferred => {
                let _ = std::fs::remove_file(&path);
                Err("这条内容暂时没能写入，请重试 / the note could not be written yet".into())
            }
        }
    }
}

/// Whether the text claims to be an encrypted note.
///
/// A phone cannot produce a real ciphertext for this app, so any such claim is
/// either a misunderstanding or an attempt to smuggle a secret past the
/// plaintext-only rule. Both are answered with a reason instead of a note.
fn claims_encryption(body: &str) -> bool {
    body.lines().take(24).any(|line| {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("encrypted:") {
            let value = value.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
            return matches!(value.as_str(), "true" | "yes" | "1");
        }
        line.starts_with("crypto:")
    })
}

/// Hidden files (`.DS_Store`, editor locks) are storage noise, not external
/// input. Every other regular file is a candidate: the contract recommends
/// `.md` / `.txt`, but a script that writes an extensionless file still works,
/// and a binary file is rejected with a readable reason instead of being
/// silently ignored or deleted.
fn is_inbox_candidate(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| !name.starts_with('.'))
}

/// Front matter is optional: a body-only file is the minimal external write.
fn parse_external_note(raw: &str) -> Result<(Note, String), String> {
    let raw = raw.trim_start_matches('\u{feff}');
    let normalized = raw.replace("\r\n", "\n");
    if normalized.split('\n').next().map(str::trim_end) != Some("---") {
        let body = normalized
            .strip_suffix('\n')
            .unwrap_or(&normalized)
            .to_owned();
        return Ok((Note::default(), body));
    }

    match parse(&normalized) {
        Ok(note) => {
            let body = note.body.clone();
            Ok((note, body))
        }
        Err(_) => Err(
            "front matter 解析失败：请检查首行 --- 与结束的 --- 之间是否为合法 YAML；文件仍留在 inbox"
                .into(),
        ),
    }
}

fn blank_to_none(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn note_file_exists(store: &NoteStore, id: &str) -> bool {
    store.abs_path(&store.new_note_path(id)).exists()
}

/// A ULID that no note file and no imported note in this sweep already uses.
fn fresh_id(used_ids: &HashSet<String>, store: &NoteStore) -> String {
    loop {
        let id = ulid::Ulid::generate().to_string();
        if !used_ids.contains(&id) && !note_file_exists(store, &id) {
            return id;
        }
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(dir: &Path) -> Core {
        Core::open(dir, &dir.join("index.sqlite")).unwrap()
    }

    fn write_inbox(dir: &Path, name: &str, content: &str) -> PathBuf {
        let inbox = dir.join("inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        let path = inbox.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn a_body_only_file_becomes_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(dir.path(), "idea.md", "只有正文");

        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 1);
        assert_eq!(report.deferred, 0);
        assert!(report.issues.is_empty(), "{report:?}");

        let notes = c.list();
        assert_eq!(notes.len(), 1);
        let note = &notes[0].note;
        assert_eq!(note.body, "只有正文");
        assert!(is_safe_id(&note.id), "a missing id must become a safe ULID");
        assert_eq!(note.source_app.as_deref(), Some(INBOX_SOURCE_APP));
        assert_eq!(note.created.len(), 24, "{}", note.created);
        assert_eq!(note.created, note.updated);

        // The source file moved out of the inbox, not duplicated into notes.
        assert!(!dir.path().join("inbox/idea.md").exists());
        let archived = std::fs::read_dir(dir.path().join(".inbox-archive"))
            .unwrap()
            .count();
        assert_eq!(archived, 1);
    }

    #[test]
    fn missing_id_and_times_are_filled_in() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(
            dir.path(),
            "from-script.md",
            "---\ntitle: 自定义属性\n---\n\n正文",
        );

        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 1);
        let rel = c.list()[0].rel_path.clone();
        let note = c.get(&rel).unwrap().note;

        assert!(is_safe_id(&note.id), "the generated id must be a safe name");
        assert_eq!(note.created, note.updated);
        assert_eq!(note.created.len(), 24, "{}", note.created);
        assert!(
            note.extra.iter().any(|field| field.key == "title"),
            "a user property must survive the import: {:?}",
            note.extra
        );
    }

    #[test]
    fn an_existing_id_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        let existing = Note {
            id: "COLLIDE".into(),
            created: "2026-01-01T00:00:00.000Z".into(),
            updated: "2026-01-01T00:00:00.000Z".into(),
            body: "existing body".into(),
            ..Default::default()
        };
        c.import_note(existing).unwrap();

        write_inbox(
            dir.path(),
            "collision.md",
            "---\nid: COLLIDE\n---\n\nincoming body",
        );
        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 1, "the incoming file is still imported");
        assert_eq!(
            c.store.load("notes/COLLIDE.md").unwrap().body,
            "existing body",
            "the old note must keep its exact bytes"
        );

        let notes = c.list();
        assert_eq!(notes.len(), 2);
        let incoming = notes
            .iter()
            .find(|record| record.note.body == "incoming body")
            .expect("the incoming note");
        assert_ne!(incoming.note.id, "COLLIDE", "a fresh identity is used");
    }

    #[test]
    fn a_file_still_being_written_is_deferred() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(dir.path(), "half.md", "写到一半");

        let report = c.import_inbox(Duration::from_secs(60));
        assert_eq!(report.imported, 0);
        assert_eq!(report.deferred, 1);
        assert!(dir.path().join("inbox/half.md").exists());
        assert!(c.list().is_empty());

        // The same file imports once it is old enough.
        let later = c.import_inbox(Duration::ZERO);
        assert_eq!(later.imported, 1);
        assert_eq!(c.list().len(), 1);
    }

    #[test]
    fn unparsable_front_matter_stays_in_inbox_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(dir.path(), "broken.md", "---\nid: X\n\n正文");

        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 0);
        assert_eq!(report.issues.len(), 1, "{report:?}");
        assert_eq!(report.issues[0].file, "broken.md");
        assert!(
            report.issues[0].reason.contains("front matter"),
            "{:?}",
            report.issues
        );
        assert!(
            dir.path().join("inbox/broken.md").exists(),
            "a rejected file must never be deleted"
        );
        assert!(c.list().is_empty());
    }

    #[test]
    fn a_file_claiming_encryption_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(
            dir.path(),
            "encrypted.md",
            "---\nencrypted: true\ncrypto:\n  alg: aes-256-gcm\n  nonce: abc\n---\n\nY2lwaGVy",
        );

        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 0);
        assert_eq!(report.issues.len(), 1, "{report:?}");
        assert!(
            report.issues[0].reason.contains("加密"),
            "{:?}",
            report.issues
        );
        assert!(dir.path().join("inbox/encrypted.md").exists());
        assert!(c.list().is_empty());
    }

    #[test]
    fn a_body_that_looks_like_a_key_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(
            dir.path(),
            "token.txt",
            "ghp_abcdefghijklmnopqrstuvwx1234567890",
        );

        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 0);
        assert_eq!(report.issues.len(), 1, "{report:?}");
        assert!(
            report.issues[0].reason.contains("密钥"),
            "{:?}",
            report.issues
        );
        assert!(c.list().is_empty());
    }

    #[test]
    fn an_extensionless_plaintext_file_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(dir.path(), "from-script", "没有扩展名");

        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 1, "{report:?}");
        assert_eq!(c.list()[0].note.body, "没有扩展名");
    }

    #[test]
    fn an_empty_front_matter_block_is_still_a_body_only_note() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(dir.path(), "empty-front.md", "---\n---\n\n正文");

        let report = c.import_inbox(Duration::ZERO);
        assert_eq!(report.imported, 1, "{report:?}");
        assert_eq!(c.list()[0].note.body, "正文");
    }

    #[test]
    fn a_repeated_import_does_not_create_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        write_inbox(dir.path(), "repeat.md", "same body");

        assert_eq!(c.import_inbox(Duration::ZERO).imported, 1);
        assert_eq!(c.list().len(), 1);

        // Simulate the same source file being dropped off again.
        let archived = std::fs::read_dir(dir.path().join(".inbox-archive"))
            .unwrap()
            .flatten()
            .next()
            .expect("the archived source")
            .path();
        std::fs::copy(&archived, dir.path().join("inbox/repeat.md")).unwrap();

        let again = c.import_inbox(Duration::ZERO);
        assert_eq!(again.imported, 0);
        assert_eq!(again.duplicates, 1);
        assert_eq!(c.list().len(), 1, "a repeat import must not add a note");
        assert!(!dir.path().join("inbox/repeat.md").exists());
    }

    #[test]
    fn a_lan_capture_becomes_an_ordinary_note_with_its_source() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());

        let outcome = c.import_lan_capture("手机上记的一条").unwrap();
        let LanCapture::Created { rel_path } = outcome else {
            panic!("expected a new note, got {outcome:?}");
        };

        // Immediately visible in the list, through the same index update as any
        // other inbox import.
        let notes = c.list();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].rel_path, rel_path);
        assert_eq!(notes[0].body, "手机上记的一条");
        assert_eq!(notes[0].note.source_app.as_deref(), Some(LAN_SOURCE_APP));
        let stored = c.store.load(&rel_path).expect("the note file");
        assert!(
            stored.import_key.is_some(),
            "the note keeps the inbox identity in its front matter"
        );
        assert!(
            is_safe_id(&notes[0].note.id),
            "the id must be a safe file name: {}",
            notes[0].note.id
        );

        // The page's own file does not stay in `inbox/`.
        assert_eq!(
            std::fs::read_dir(dir.path().join("inbox")).unwrap().count(),
            0
        );
    }

    #[test]
    fn the_same_lan_text_twice_is_one_note() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        assert!(matches!(
            c.import_lan_capture("同一句话").unwrap(),
            LanCapture::Created { .. }
        ));

        let again = c.import_lan_capture("同一句话").unwrap();
        let LanCapture::Duplicate { rel_path } = again else {
            panic!("a repeat send must be a duplicate, got {again:?}");
        };
        assert!(!rel_path.is_empty(), "the existing note is reported back");
        assert_eq!(c.list().len(), 1);
    }

    #[test]
    fn text_that_arrived_through_both_doors_stays_one_note() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        // First through `inbox/`, under a name a script chose.
        write_inbox(dir.path(), "from-desktop.md", "同一句话");
        assert_eq!(c.import_inbox(Duration::ZERO).imported, 1);

        // Then from the phone: the file name differs but the content hash is the
        // inbox rule's other half, so this is the same note.
        let outcome = c.import_lan_capture("同一句话").unwrap();
        assert!(
            matches!(outcome, LanCapture::Duplicate { .. }),
            "{outcome:?}"
        );
        assert_eq!(c.list().len(), 1);
    }

    #[test]
    fn a_lan_capture_that_looks_like_key_material_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());

        let error = c
            .import_lan_capture("ghp_abcdefghijklmnopqrstuvwx1234567890")
            .expect_err("key material must not be stored");
        assert!(error.contains("密钥"), "{error}");
        assert!(c.list().is_empty());
        let inbox = dir.path().join("inbox");
        let leftovers = if inbox.is_dir() {
            std::fs::read_dir(&inbox).unwrap().count()
        } else {
            0
        };
        assert_eq!(leftovers, 0, "a refused capture leaves nothing behind");
    }

    #[test]
    fn a_lan_capture_that_claims_encryption_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());

        let error = c
            .import_lan_capture("encrypted: true\n\nY2lwaGVy")
            .expect_err("an encryption claim must be refused");
        assert!(error.contains("加密"), "{error}");
        assert!(c.list().is_empty());
    }

    #[test]
    fn a_blank_lan_capture_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        assert!(c.import_lan_capture("   \n\n  ").is_err());
        assert!(c.list().is_empty());
    }

    #[test]
    fn a_lan_capture_keeps_markdown_and_line_breaks() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        c.import_lan_capture("- [ ] 买牛奶\r\n- 写周报  ").unwrap();
        let notes = c.list();
        assert_eq!(notes[0].body, "- [ ] 买牛奶\n- 写周报");
    }
}
