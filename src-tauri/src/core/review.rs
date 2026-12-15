// Daily review, first version: today's captures, open todos and dormant notes.
//
// Everything here is a local rule. No AI, no network, and no full bodies cross
// the IPC boundary: the digest is metadata plus a one-line preview, and the
// frontend fetches a body only when the user actually acts on a note.

use std::collections::HashSet;
use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::civil::Weekday;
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

/// One category's share of the week's newly created notes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyCategory {
    pub category: String,
    pub count: usize,
}

/// One source label's share of the week's newly created notes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklySource {
    /// App name or URL host; empty means the note was created directly.
    pub source: String,
    pub count: usize,
}

/// One cached local day of review counts (last week's history).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewHistoryEntry {
    pub day: String,
    pub captured: usize,
    pub todos: usize,
}

/// The Friday/Sunday weekly review, computed from local data only.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyDigest {
    /// Monday of the week (`YYYY-MM-DD`, local).
    pub week_start: String,
    /// Sunday of the week (`YYYY-MM-DD`, local).
    pub week_end: String,
    pub new_count: usize,
    pub categories: Vec<WeeklyCategory>,
    pub top_sources: Vec<WeeklySource>,
    pub completed_todos: usize,
    pub awakened: usize,
    /// Local review history for the week so far, newest day first.
    pub history: Vec<ReviewHistoryEntry>,
}

/// The three blocks of the daily review plus the weekly digest on Fri/Sun.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDigest {
    /// Local day the digest was built for (`YYYY-MM-DD`).
    pub day: String,
    pub captured: Vec<ReviewCaptured>,
    pub todos: Vec<ReviewTodo>,
    pub older: Vec<ReviewOlder>,
    /// Present only on local Fridays and Sundays.
    pub weekly: Option<WeeklyDigest>,
}

/// A task completion that happened between two saves: newly checked tasks in
/// `new` that were not already checked in `old`. Pure text comparison, no
/// persistence.
pub(super) fn count_newly_completed(old: &str, new: &str) -> usize {
    let old_tasks = scan_tasks(old);
    let old_checked: HashSet<String> = old_tasks
        .iter()
        .filter(|task| task.checked)
        .map(|task| task.text.clone())
        .collect();
    let new_tasks = scan_tasks(new);
    new_tasks
        .iter()
        .filter(|task| task.checked && !old_checked.contains(&task.text))
        .count()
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
                weekly: None,
            };
        };
        let captured: Vec<ReviewCaptured> = self
            .index
            .list_created_between(&today.start, &today.end, CAPTURED_LIMIT)
            .into_iter()
            .map(|indexed| self.review_captured(indexed))
            .collect();
        let todos = self.review_open_todos(TODO_LIMIT);
        // "超过 30 天未更新" is a duration, so it is measured from the instant
        // rather than from a calendar day (`Span::days` is a calendar unit and
        // does not apply to an absolute instant).
        let now_text = time::rfc3339(now);
        let cutoff = now
            .checked_sub(jiff::SignedDuration::from_hours(DORMANT_AFTER_DAYS * 24))
            .map(time::rfc3339)
            .unwrap_or_else(|_| today.start.clone());
        let older: Vec<ReviewOlder> = self
            .index
            .list_review_dormant(&cutoff, &now_text, DORMANT_LIMIT)
            .into_iter()
            .map(review_older)
            .collect();

        // Local review history: one upsert per local day, never leaving the
        // machine. Older than 120 days is dropped to keep the table bounded.
        let keep_from = now
            .checked_sub(jiff::SignedDuration::from_hours(120 * 24))
            .ok()
            .and_then(|past| time::local_day(past, tz))
            .map(|day| day.key)
            .unwrap_or_else(|| today.key.clone());
        self.index.upsert_review_history(
            &today.key,
            &now_text,
            captured.len(),
            todos.len(),
            older.len(),
            &keep_from,
        );

        let weekly = self.weekly_digest_at(now, tz, &today.key);

        ReviewDigest {
            day: today.key,
            captured,
            todos,
            older,
            weekly,
        }
    }

    /// The weekly review, present only on local Fridays and Sundays.
    fn weekly_digest_at(&self, now: Timestamp, tz: &TimeZone, today: &str) -> Option<WeeklyDigest> {
        let week = time::local_week(now, tz)?;
        if !matches!(week.weekday, Weekday::Friday | Weekday::Sunday) {
            return None;
        }
        let new_count = self.index.count_created_between(&week.start, &week.end);
        let categories = self
            .index
            .category_counts_created_between(&week.start, &week.end)
            .into_iter()
            .map(|(category, count)| WeeklyCategory { category, count })
            .collect();
        let top_sources = self
            .index
            .source_counts_created_between(&week.start, &week.end)
            .into_iter()
            .take(5)
            .map(|(source, count)| WeeklySource { source, count })
            .collect();
        let completed_todos = self
            .index
            .count_todo_completions_between(&week.start, &week.end);
        let awakened = self
            .index
            .count_review_opened_between(&week.start, &week.end);
        let history = self
            .index
            .review_history_between(&week.start_key, today, 7)
            .into_iter()
            .map(|(day, captured, todos)| ReviewHistoryEntry {
                day,
                captured,
                todos,
            })
            .collect();
        Some(WeeklyDigest {
            week_start: week.start_key,
            week_end: week.end_key,
            new_count,
            categories,
            top_sources,
            completed_todos,
            awakened,
            history,
        })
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

    /// Pushes one note out of "旧事重提" for seven days.
    pub fn snooze_review_note(&self, rel_path: &str) {
        self.snooze_review_note_at(rel_path, Timestamp::now());
    }

    /// [`Self::snooze_review_note`] with an explicit instant, for tests.
    pub(super) fn snooze_review_note_at(&self, rel_path: &str, now: Timestamp) {
        let until = now
            .checked_add(jiff::SignedDuration::from_hours(REVIEW_SNOOZE_DAYS * 24))
            .map(time::rfc3339)
            .unwrap_or_else(|_| now_rfc3339());
        self.index.snooze_review(rel_path, &until);
    }
}

/// How long "延后 7 天" keeps a dormant note out of the review.
pub const REVIEW_SNOOZE_DAYS: i64 = 7;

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

    #[test]
    fn newly_completed_tasks_are_unchecked_to_checked_only() {
        assert_eq!(
            count_newly_completed("- [ ] a\n- [x] b", "- [x] a\n- [x] b"),
            1
        );
        // Re-saving the same checked body is not a new completion.
        assert_eq!(
            count_newly_completed("- [x] a\n- [x] b", "- [x] a\n- [x] b"),
            0
        );
        // Unchecking is not a completion, and code-block lookalikes are ignored.
        assert_eq!(count_newly_completed("- [x] a", "- [ ] a"), 0);
        assert_eq!(
            count_newly_completed(
                "```\n- [ ] code\n```\n- [ ] real",
                "```\n- [x] code\n```\n- [x] real"
            ),
            1
        );
    }

    #[test]
    fn ticking_a_task_through_save_records_a_completion() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(Some("- [ ] 交季度报表".into()), None).unwrap();
        c.save(
            &rec.rel_path,
            crate::core::NotePatch {
                body: Some("- [x] 交季度报表".into()),
                ..Default::default()
            },
        )
        .unwrap();
        // Re-saving the same body must not double count.
        c.save(
            &rec.rel_path,
            crate::core::NotePatch {
                body: Some("- [x] 交季度报表".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let count = c
            .index
            .count_todo_completions_between("1970-01-01T00:00:00.000Z", "2999-01-01T00:00:00.000Z");
        assert_eq!(count, 1);
    }

    #[test]
    fn weekly_digest_appears_only_on_friday_or_sunday() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let tz = jiff::tz::offset(8).to_time_zone();

        let mut chrome = note(
            "01WEEKLYCHROME00000000001",
            "2026-12-16T04:00:00.000Z",
            "2026-12-16T04:00:00.000Z",
            "chrome clip",
        );
        chrome.source_app = Some("Chrome".into());
        c.import_note(chrome).unwrap();
        let mut link = note(
            "01WEEKLYLINK000000000001",
            "2026-12-17T04:00:00.000Z",
            "2026-12-17T04:00:00.000Z",
            "web clip",
        );
        link.source_url = Some("https://www.example.com/post".into());
        c.import_note(link).unwrap();
        c.import_note(note(
            "01WEEKLYPLAIN00000000001",
            "2026-12-17T05:00:00.000Z",
            "2026-12-17T05:00:00.000Z",
            "direct note",
        ))
        .unwrap();
        // Outside the week: not counted.
        c.import_note(note(
            "01WEEKLYOLD0000000000001",
            "2026-12-01T04:00:00.000Z",
            "2026-12-01T04:00:00.000Z",
            "old note",
        ))
        .unwrap();
        c.index.record_todo_completions(
            &c.store.new_note_path("01WEEKLYPLAIN00000000001"),
            2,
            "2026-12-17T05:00:00.000Z",
        );
        c.index.mark_review_opened(
            &c.store.new_note_path("01WEEKLYLINK000000000001"),
            "2026-12-17T06:00:00.000Z",
        );

        // Tuesday: no weekly digest.
        let tuesday = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        assert!(c.review_digest_at(tuesday, &tz).weekly.is_none());

        // Friday 2026-12-18 12:00 +08:00.
        let friday = "2026-12-18T04:00:00Z".parse::<Timestamp>().unwrap();
        let digest = c.review_digest_at(friday, &tz);
        let weekly = digest.weekly.expect("Friday has a weekly digest");
        assert_eq!(weekly.week_start, "2026-12-14");
        assert_eq!(weekly.week_end, "2026-12-20");
        assert_eq!(weekly.new_count, 3);
        assert_eq!(weekly.completed_todos, 2);
        assert_eq!(weekly.awakened, 1);
        assert_eq!(
            weekly
                .categories
                .iter()
                .map(|c| (c.category.as_str(), c.count))
                .collect::<Vec<_>>(),
            vec![("note", 3)]
        );
        let sources: Vec<(&str, usize)> = weekly
            .top_sources
            .iter()
            .map(|s| (s.source.as_str(), s.count))
            .collect();
        assert!(sources.contains(&("Chrome", 1)));
        assert!(sources.contains(&("example.com", 1)));
        assert!(sources.contains(&("", 1)));
        // Today's local review was recorded and is visible in the history.
        assert_eq!(
            weekly.history.first().map(|h| h.day.as_str()),
            Some("2026-12-18")
        );

        // Sunday also has one; the local week is the same.
        let sunday = "2026-12-20T04:00:00Z".parse::<Timestamp>().unwrap();
        let sunday_weekly = c
            .review_digest_at(sunday, &tz)
            .weekly
            .expect("Sunday has a weekly digest");
        assert_eq!(sunday_weekly.week_start, "2026-12-14");
        assert_eq!(sunday_weekly.new_count, 3);
    }

    #[test]
    fn snoozing_a_dormant_note_hides_it_for_seven_days() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let old = "2026-10-01T00:00:00.000Z";
        let id = "01SNOOZEDORMANT000000001";
        c.import_note(note(id, old, old, "dormant plain note"))
            .unwrap();
        let rel = c.store.new_note_path(id);
        let tz = jiff::tz::offset(8).to_time_zone();
        let now = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        assert_eq!(c.review_digest_at(now, &tz).older.len(), 1);

        c.snooze_review_note_at(&rel, now);
        // Hidden immediately and six days later.
        assert!(c.review_digest_at(now, &tz).older.is_empty());
        let six_days = "2026-12-21T04:00:00Z".parse::<Timestamp>().unwrap();
        assert!(c.review_digest_at(six_days, &tz).older.is_empty());
        // Comes back after the seven days are up.
        let after = "2026-12-22T05:00:00Z".parse::<Timestamp>().unwrap();
        assert_eq!(c.review_digest_at(after, &tz).older.len(), 1);
    }
}
