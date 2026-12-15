// Daily review, first version: today's captures, open todos and dormant notes.
//
// Everything here is a local rule. No AI, no network, and no full bodies cross
// the IPC boundary: the digest is metadata plus a one-line preview, and the
// frontend fetches a body only when the user actually acts on a note.

use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use regex::Regex;
use serde::Serialize;

use super::*;

/// "今天捕获了什么": at most this many notes.
const CAPTURED_LIMIT: usize = 6;
/// "还没做完的": at most this many open tasks.
const TODO_LIMIT: usize = 5;
/// "旧事重提": at most this many dormant notes.
const DORMANT_LIMIT: usize = 3;
/// How long a note must sit untouched before it may be resurfaced.
const DORMANT_AFTER_DAYS: i64 = 30;
/// Characters kept in a digest preview line. Cards show less; this is only
/// enough to recognise the note.
const PREVIEW_CHARS: usize = 120;

/// One note captured today. Encrypted notes carry no body while the vault is
/// locked, and notes merely *filed* as secrets (not encrypted) never carry one
/// here at all: the UI shows a mask instead of text.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCaptured {
    pub rel_path: String,
    pub preview: String,
    pub category: String,
    pub created: String,
    pub updated: String,
    pub encrypted: bool,
    pub locked: bool,
    /// Filed as a secret without being encrypted, so the digest shows no body.
    /// Distinct from `locked`: one is a category, the other a security
    /// boundary, and the two masks say different things to the user.
    pub secret_masked: bool,
    pub pinned: bool,
    pub category_override: Option<String>,
}

/// One unchecked `- [ ]` task, aggregated across notes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewTodo {
    pub rel_path: String,
    /// Position of the task within its note body, using the same numbering as
    /// the todo view so checking it here flips the right marker.
    pub task_index: usize,
    pub text: String,
    pub updated: String,
}

/// One dormant note offered for a revisit.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewOlder {
    pub rel_path: String,
    pub preview: String,
    pub category: String,
    pub created: String,
    pub updated: String,
    pub pinned: bool,
    pub category_override: Option<String>,
}

/// The three blocks of the daily review.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDigest {
    /// Local day the digest was built for (`YYYY-MM-DD`).
    pub day: String,
    pub captured: Vec<ReviewCaptured>,
    pub todos: Vec<ReviewTodo>,
    pub older: Vec<ReviewOlder>,
}

/// A task line found in a note body, with the same rules as `todos.ts`.
struct TaskLine {
    checked: bool,
    text: String,
}

fn fence_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[ \t]{0,3}(`{3,}|~{3,})").expect("fence regex"))
}

fn task_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^([ \t]*(?:[-*+]|\d+\.)[ \t]+\[)([ xX])(\])(?:[ \t]|$)").expect("task regex")
    })
}

fn list_bullet_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\s*)([-*+]|\d+\.)\s+").expect("bullet regex"))
}

/// Mirrors `scanTasks` in `src/lib/todos.ts`, including fenced and 4-space
/// indented code blocks.
///
/// The review reuses the todo view's task indexes, so the two scanners have to
/// agree exactly: a divergence would let "check this task" tick a different
/// one. Written as the same state machine rather than a simpler Markdown parse
/// for that reason.
fn scan_tasks(body: &str) -> Vec<TaskLine> {
    let mut tasks = Vec::new();
    let mut fence_char: Option<char> = None;
    let mut fence_len = 0usize;
    let mut in_indented_code = false;
    let mut previous_blank = true;
    let mut previous_was_list = false;

    for raw in body.split('\n') {
        let clean = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(caps) = fence_re().captures(clean) {
            let marker = caps.get(1).map(|m| m.as_str()).unwrap_or_default();
            let ch = marker.chars().next().unwrap_or('`');
            match fence_char {
                None => {
                    fence_char = Some(ch);
                    fence_len = marker.len();
                }
                Some(open) if open == ch && marker.len() >= fence_len && clean.trim() == marker => {
                    fence_char = None;
                    fence_len = 0;
                }
                _ => {}
            }
            in_indented_code = false;
            previous_blank = false;
            previous_was_list = false;
            continue;
        }

        if fence_char.is_none() {
            let blank = clean.trim().is_empty();
            let indented = clean.starts_with("    ") || clean.starts_with('\t');
            let list_line = list_bullet_re().is_match(clean);
            if in_indented_code {
                if blank || indented {
                    continue;
                }
                in_indented_code = false;
            }
            if blank {
                previous_blank = true;
                continue;
            }
            // Indented code needs a blank line before it, and a nested task
            // under a list item is still a task, not code.
            if indented && previous_blank && !(list_line && previous_was_list) {
                in_indented_code = true;
                previous_blank = false;
                previous_was_list = false;
                continue;
            }
            if let Some(caps) = task_line_re().captures(clean) {
                let prefix = caps.get(1).expect("prefix");
                let checked = caps.get(2).map(|m| m.as_str()) != Some(" ");
                let text = clean
                    .get(prefix.end() + 2..)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                tasks.push(TaskLine { checked, text });
            }
            previous_blank = false;
            previous_was_list = list_line;
        }
    }
    tasks
}

/// First non-empty line, trimmed and capped. The frontend strips Markdown
/// markers for display; the digest stays plain text.
fn preview_line(body: &str) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    line.chars().take(PREVIEW_CHARS).collect()
}

impl Core {
    /// Today's review, built from the index with the vault rules applied.
    pub fn review_digest(&self) -> ReviewDigest {
        self.review_digest_at(Timestamp::now(), &TimeZone::system())
    }

    /// [`Self::review_digest`] with an explicit instant and zone, so the local
    /// day boundary is testable without waiting for a particular hour.
    pub(super) fn review_digest_at(&self, now: Timestamp, tz: &TimeZone) -> ReviewDigest {
        let Some(today) = time::local_day(now, tz) else {
            return ReviewDigest {
                day: String::new(),
                captured: Vec::new(),
                todos: Vec::new(),
                older: Vec::new(),
            };
        };
        let captured = self
            .index
            .list_created_between(&today.start, &today.end, CAPTURED_LIMIT)
            .into_iter()
            .map(|indexed| self.review_captured(indexed))
            .collect();
        let todos = self.review_open_todos(TODO_LIMIT);
        // "超过 30 天未更新" is a duration, so it is measured from the instant
        // rather than from a calendar day (`Span::days` is a calendar unit and
        // does not apply to an absolute instant).
        let cutoff = now
            .checked_sub(jiff::SignedDuration::from_hours(DORMANT_AFTER_DAYS * 24))
            .map(time::rfc3339)
            .unwrap_or_else(|_| today.start.clone());
        let older = self
            .index
            .list_review_dormant(&cutoff, DORMANT_LIMIT)
            .into_iter()
            .map(review_older)
            .collect();
        ReviewDigest {
            day: today.key,
            captured,
            todos,
            older,
        }
    }

    fn review_captured(&self, indexed: IndexedNote) -> ReviewCaptured {
        let IndexedNote {
            rel_path,
            note,
            category,
            ..
        } = indexed;
        let encrypted = note.encrypted;
        let locked = encrypted && !self.vault.is_unlocked();
        // A note filed as a secret has no body in the index and must not have
        // one echoed here either — the review is a place to *see* notes, not a
        // second way to read a body the user hid.
        let secret_masked = body_withheld(&note, &category);
        let plain = if encrypted {
            if locked {
                ""
            } else {
                self.decrypted
                    .get(&rel_path)
                    .map(|body| body.as_str())
                    .unwrap_or("")
            }
        } else if secret_masked {
            ""
        } else {
            note.body.as_str()
        };
        ReviewCaptured {
            preview: preview_line(plain),
            category,
            created: note.created.clone(),
            updated: note.updated.clone(),
            encrypted,
            locked,
            secret_masked,
            pinned: note.pinned,
            category_override: note.category_override.clone(),
            rel_path,
        }
    }

    /// Open tasks across notes, newest-updated note first: the design's
    /// "prefer notes changed since yesterday" falls out of that ordering
    /// without a second pass over the library.
    fn review_open_todos(&self, limit: usize) -> Vec<ReviewTodo> {
        let mut todos: Vec<ReviewTodo> = Vec::new();
        let result = self.index.for_each_plain_note(|rel, updated, body| {
            for (index, task) in scan_tasks(body).into_iter().enumerate() {
                if task.checked || task.text.is_empty() {
                    continue;
                }
                todos.push(ReviewTodo {
                    rel_path: rel.to_owned(),
                    task_index: index,
                    text: task.text,
                    updated: updated.to_owned(),
                });
                if todos.len() >= limit {
                    return false;
                }
            }
            true
        });
        if let Err(err) = result {
            eprintln!("索引读取失败（回顾待办）: {err}");
        }
        todos
    }

    /// Records that notes were opened from the review, so the dormant block
    /// does not offer them again.
    pub fn mark_review_opened(&self, rel_paths: &[String]) {
        if rel_paths.is_empty() {
            return;
        }
        let at = now_rfc3339();
        for rel in rel_paths {
            self.index.mark_review_opened(rel, &at);
        }
    }
}

fn review_older(indexed: IndexedNote) -> ReviewOlder {
    let IndexedNote {
        rel_path,
        note,
        category,
        ..
    } = indexed;
    ReviewOlder {
        preview: preview_line(&note.body),
        category,
        created: note.created,
        updated: note.updated,
        pinned: note.pinned,
        category_override: note.category_override,
        rel_path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(dir: &std::path::Path) -> Core {
        Core::open(dir, &dir.join("index.sqlite")).unwrap()
    }

    fn note(id: &str, created: &str, updated: &str, body: &str) -> Note {
        Note {
            id: id.into(),
            created: created.into(),
            updated: updated.into(),
            body: body.into(),
            ..Default::default()
        }
    }

    /// Only tasks that `todos.ts` would count, at the same indexes.
    #[test]
    fn task_scan_matches_the_todo_view() {
        let body = [
            "```md",
            "- [ ] example inside fence",
            "```",
            "",
            "intro",
            "",
            "    - [ ] example inside code",
            "",
            "- [ ] parent",
            "- [x] done",
            "",
            "    - [ ] child",
        ]
        .join("\n");
        let tasks = scan_tasks(&body);
        let texts: Vec<(&str, bool)> = tasks
            .iter()
            .map(|task| (task.text.as_str(), task.checked))
            .collect();
        assert_eq!(
            texts,
            vec![("parent", false), ("done", true), ("child", false)]
        );
    }

    #[test]
    fn local_midnight_decides_which_notes_are_today() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        // 23:30 on the 14th local (+08:00): yesterday by the local calendar.
        c.import_note(note(
            "01REVIEWBEFORE000000000001",
            "2026-12-14T15:30:00.000Z",
            "2026-12-14T15:30:00.000Z",
            "before local midnight",
        ))
        .unwrap();
        // 00:30 on the 15th local: today, even though UTC still says the 14th.
        c.import_note(note(
            "01REVIEWAFTER0000000000001",
            "2026-12-14T16:30:00.000Z",
            "2026-12-14T16:30:00.000Z",
            "# after local midnight",
        ))
        .unwrap();

        let now = "2026-12-14T23:30:00Z".parse::<Timestamp>().unwrap();
        let tz = jiff::tz::offset(8).to_time_zone();
        let digest = c.review_digest_at(now, &tz);
        assert_eq!(digest.day, "2026-12-15");
        assert_eq!(digest.captured.len(), 1);
        assert_eq!(digest.captured[0].preview, "# after local midnight");
    }

    #[test]
    fn captured_notes_are_capped_and_newest_first() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        for minute in 0..8 {
            let stamp = format!("2026-12-15T02:0{minute}:00.000Z");
            c.import_note(note(
                &format!("01REVIEWCAP{minute:020}"),
                &stamp,
                &stamp,
                &format!("capture {minute}"),
            ))
            .unwrap();
        }
        let now = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        let tz = jiff::tz::offset(8).to_time_zone();
        let digest = c.review_digest_at(now, &tz);
        assert_eq!(digest.captured.len(), CAPTURED_LIMIT);
        assert_eq!(digest.captured[0].preview, "capture 7");
    }

    #[test]
    fn open_todos_come_from_the_newest_notes_first() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        c.import_note(note(
            "01REVIEWOLD000000000000001",
            "2026-11-01T00:00:00.000Z",
            "2026-11-01T00:00:00.000Z",
            "- [ ] old task\n",
        ))
        .unwrap();
        c.import_note(note(
            "01REVIEWNEW000000000000001",
            "2026-12-14T00:00:00.000Z",
            "2026-12-14T00:00:00.000Z",
            "- [ ] fresh task\n- [x] finished\n- [ ] second fresh",
        ))
        .unwrap();

        let now = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        let tz = jiff::tz::offset(8).to_time_zone();
        let digest = c.review_digest_at(now, &tz);
        assert_eq!(
            digest
                .todos
                .iter()
                .map(|todo| todo.text.as_str())
                .collect::<Vec<_>>(),
            vec!["fresh task", "second fresh", "old task"]
        );
        // The index is the task position, checked or not, as in `todos.ts`.
        assert_eq!(digest.todos[1].task_index, 2);
    }

    #[test]
    fn dormant_notes_skip_recent_secret_and_encrypted_ones() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let old = "2026-10-01T00:00:00.000Z";
        c.import_note(note(
            "01REVIEWDORMANT00000000001",
            old,
            old,
            "dormant plain note",
        ))
        .unwrap();
        c.import_note(note(
            "01REVIEWRECENT000000000001",
            "2026-12-10T00:00:00.000Z",
            "2026-12-10T00:00:00.000Z",
            "recent note",
        ))
        .unwrap();
        c.import_note(note(
            "01REVIEWSECRET000000000001",
            old,
            old,
            "sk-abcdefghijklmnopqrstuvwxyz0123456789",
        ))
        .unwrap();
        let mut encrypted = note("01REVIEWCRYPT0000000000001", old, old, "ciphertext");
        encrypted.encrypted = true;
        encrypted.secret = true;
        c.import_note(encrypted).unwrap();

        let now = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        let tz = jiff::tz::offset(8).to_time_zone();
        let digest = c.review_digest_at(now, &tz);
        assert_eq!(
            digest
                .older
                .iter()
                .map(|item| item.rel_path.clone())
                .collect::<Vec<_>>(),
            vec![c.store.new_note_path("01REVIEWDORMANT00000000001")]
        );

        // Once opened from the review, a dormant note is not offered again.
        c.mark_review_opened(&[digest.older[0].rel_path.clone()]);
        let again = c.review_digest_at(now, &tz);
        assert!(again.older.is_empty());
    }

    #[test]
    fn a_locked_encrypted_capture_shows_metadata_only() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let stamp = "2026-12-15T02:00:00.000Z";
        let mut encrypted = note(
            "01REVIEWLOCKED000000000001",
            stamp,
            stamp,
            "ciphertext-that-must-not-leak",
        );
        encrypted.encrypted = true;
        encrypted.secret = true;
        c.import_note(encrypted).unwrap();

        let now = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        let tz = jiff::tz::offset(8).to_time_zone();
        let digest = c.review_digest_at(now, &tz);
        assert_eq!(digest.captured.len(), 1);
        assert!(digest.captured[0].encrypted);
        assert!(digest.captured[0].locked);
        // "加密" is the mask here, not "分类为密钥".
        assert!(!digest.captured[0].secret_masked);
        assert_eq!(digest.captured[0].preview, "");
        assert_eq!(digest.captured[0].category, "secret");
    }

    /// A note filed as a secret but never encrypted shows a mask in the review
    /// too — and the mask names the category, not the vault.
    #[test]
    fn a_secret_category_capture_is_masked_without_the_vault() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let stamp = "2026-12-15T02:00:00.000Z";
        c.import_note(note(
            "01REVIEWSECRETCAP0000000001",
            stamp,
            stamp,
            "ghp_abcdefghijklmnopqrstuvwx1234567890",
        ))
        .unwrap();

        let now = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        let tz = jiff::tz::offset(8).to_time_zone();
        let digest = c.review_digest_at(now, &tz);
        assert_eq!(digest.captured.len(), 1);
        assert_eq!(digest.captured[0].category, "secret");
        assert!(!digest.captured[0].encrypted);
        assert!(!digest.captured[0].locked);
        assert!(digest.captured[0].secret_masked);
        assert_eq!(digest.captured[0].preview, "");
        // Its tasks stay out of the todo block as well: that would echo a body.
        assert!(digest.todos.is_empty());
    }
}
