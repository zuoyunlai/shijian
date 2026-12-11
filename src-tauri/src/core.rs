// Core service: all business logic above the Tauri command layer, testable
// without Tauri. Commands in `commands.rs` are thin wrappers around this.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::classify::classify;
use crate::dedup::{content_hash, normalize_body};
use crate::index::{DuplicateGroup, Index, IndexedNote};
use crate::note::Note;
use crate::store::{NoteStore, TrashEntry};

const LIST_LIMIT: usize = 10_000;

/// How long a path we wrote ourselves is remembered, so the watcher can tell
/// our own save/rename events from external edits.
const SELF_WRITE_TTL: Duration = Duration::from_secs(5);

/// Result of scanning a candidate data directory: how many notes it holds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub note_count: usize,
}

/// Counts `notes/*.md` files under `root` without parsing them. Used by the
/// first-run wizard and the "change data directory" flow to preview a folder.
pub fn scan(root: &Path) -> ScanResult {
    ScanResult {
        note_count: NoteStore::new(root.to_path_buf()).count_notes(),
    }
}

/// A note as the IPC/UI layer sees it. `Note`'s serde skips the body because the
/// file format keeps it after the front matter, so the body is carried explicitly.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    pub rel_path: String,
    pub note: Note,
    pub body: String,
    pub category: String,
}

/// Editable fields of a note. `None` leaves the stored value unchanged; `Some`
/// replaces it (`Some("")` clears a source field).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotePatch {
    pub body: String,
    pub source_title: Option<String>,
    pub source_url: Option<String>,
    pub source_app: Option<String>,
    pub color: Option<String>,
}

/// Source captured from the foreground window when a note is created, applied
/// to the new note's front matter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CapturedSource {
    pub title: String,
    pub app: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub record: NoteRecord,
    pub duplicate: Option<DuplicateInfo>,
}

/// The already-stored note a save collided with.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateInfo {
    pub rel_path: String,
    pub updated: String,
    pub source_title: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashEntryDto {
    pub trash_name: String,
    pub deleted_at: String,
    pub note: Option<Note>,
}

/// File store plus SQLite index, kept consistent by this service.
pub struct Core {
    pub store: NoteStore,
    pub index: Index,
    pub acked: HashSet<String>,
    /// Absolute paths this process wrote recently, used to ignore the watcher
    /// events our own saves generate.
    self_writes: HashMap<PathBuf, Instant>,
}

impl Core {
    /// Opens the store rooted at `root` and the index at `index_path`. An empty
    /// index is rebuilt from the files on disk so pre-existing notes show up.
    pub fn open(root: &Path, index_path: &Path) -> Result<Core> {
        if let Some(parent) = index_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create index directory {}", parent.display()))?;
        }
        let store = NoteStore::new(root.to_path_buf());
        let index = Index::open(index_path)
            .with_context(|| format!("open index at {}", index_path.display()))?;

        let mut core = Core {
            store,
            index,
            acked: HashSet::new(),
            self_writes: HashMap::new(),
        };
        if core.index.list(1).is_empty() {
            core.rebuild_index();
        }
        Ok(core)
    }

    /// Re-points the service at `root`, reopens `index_path` and rebuilds the
    /// index from the new store. The rebuild drops any rows left over from the
    /// previous root, since the index file is shared across data directories.
    pub fn switch_root(&mut self, root: &Path, index_path: &Path) -> Result<()> {
        if let Some(parent) = index_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create index directory {}", parent.display()))?;
        }
        // Build the new store/index before assigning so a failure leaves the
        // current root and index untouched.
        let store = NoteStore::new(root.to_path_buf());
        let index = Index::open(index_path)
            .with_context(|| format!("open index at {}", index_path.display()))?;

        self.store = store;
        self.index = index;
        self.acked.clear();
        // Paths under the previous root must not suppress events under the new one.
        self.self_writes.clear();
        self.rebuild_index();
        Ok(())
    }

    pub fn list(&self) -> Vec<NoteRecord> {
        self.index
            .list(LIST_LIMIT)
            .into_iter()
            .map(NoteRecord::from)
            .collect()
    }

    /// Creates a note and persists it immediately (ULID id, local RFC3339 times).
    /// A captured source, when present, becomes the note's source title/app.
    pub fn create(
        &mut self,
        body: Option<String>,
        source: Option<CapturedSource>,
    ) -> Result<NoteRecord> {
        let id = ulid::Ulid::new().to_string();
        let now = now_rfc3339();
        let (source_title, source_app) = match source {
            Some(source) => (
                (!source.title.is_empty()).then_some(source.title),
                (!source.app.is_empty()).then_some(source.app),
            ),
            None => (None, None),
        };
        let note = Note {
            id: id.clone(),
            created: now.clone(),
            updated: now,
            body: body.unwrap_or_default(),
            source_title,
            source_app,
            ..Default::default()
        };
        let rel_path = self.store.new_note_path(&id);
        self.store
            .save(&rel_path, &note)
            .with_context(|| format!("write new note {rel_path}"))?;
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        Ok(NoteRecord::new(rel_path, note))
    }

    /// Stores a pasted image under `attachments/{id}/` as the next free
    /// `img-{n}.{ext}` and returns the Markdown snippet that references it.
    /// `ext` is whitelisted (lowercase); anything else is rejected.
    pub fn save_image(&mut self, rel: &str, bytes: Vec<u8>, ext: &str) -> Result<String> {
        let ext = ext.trim().to_ascii_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
            anyhow::bail!("不支持的图片格式：{ext}");
        }
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        let Some(dir) = self.store.attachments_dir(&note.id) else {
            anyhow::bail!("note {rel} has an unsafe id: {:?}", note.id);
        };

        std::fs::create_dir_all(&dir)
            .with_context(|| format!("create attachment directory {}", dir.display()))?;
        self.record_write(dir.clone());

        let file_name = (1u64..)
            .map(|n| format!("img-{n}.{ext}"))
            .find(|name| !dir.join(name).exists())
            .expect("an unbounded sequence always has a free name");

        let path = dir.join(&file_name);
        std::fs::write(&path, bytes)
            .with_context(|| format!("write attachment {}", path.display()))?;
        self.record_write(path);
        Ok(format!("![图片](attachments/{}/{file_name})", note.id))
    }

    pub fn get(&self, rel: &str) -> Result<NoteRecord> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        Ok(NoteRecord::new(rel.to_owned(), note))
    }

    /// Writes the file and updates the index. An all-whitespace body is not
    /// written, but source/color edits still apply to the stored note (its
    /// existing body is preserved).
    pub fn save(&mut self, rel: &str, patch: NotePatch) -> Result<SaveResult> {
        let mut note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;

        let body_empty = patch.body.trim().is_empty();
        let has_metadata = patch.source_title.is_some()
            || patch.source_url.is_some()
            || patch.source_app.is_some()
            || patch.color.is_some();
        if body_empty && !has_metadata {
            // Nothing to persist: keep the stored body and timestamps.
            return Ok(SaveResult {
                record: NoteRecord::new(rel.to_owned(), note),
                duplicate: None,
            });
        }

        if !body_empty {
            note.body = patch.body;
        }
        if let Some(title) = patch.source_title {
            note.source_title = Some(title);
        }
        if let Some(url) = patch.source_url {
            note.source_url = Some(url);
        }
        if let Some(app) = patch.source_app {
            note.source_app = Some(app);
        }
        if let Some(color) = patch.color {
            note.color = Some(color);
        }
        note.updated = now_rfc3339();

        self.store
            .save(rel, &note)
            .with_context(|| format!("write note {rel}"))?;
        let written = self.store.abs_path(rel);
        self.record_write(written);
        self.upsert(rel, &note);

        let duplicate = if body_empty || self.acked.contains(rel) {
            None
        } else {
            let hash = content_hash(&note.body);
            self.index
                .find_by_hash(&hash, rel)
                .map(|other| DuplicateInfo {
                    rel_path: other.rel_path,
                    updated: other.note.updated,
                    source_title: other.note.source_title,
                })
        };

        Ok(SaveResult {
            record: NoteRecord::new(rel.to_owned(), note),
            duplicate,
        })
    }

    /// Marks a duplicate as deliberately kept: further saves stay silent.
    pub fn ack(&mut self, rel: &str) {
        self.acked.insert(rel.to_owned());
    }

    /// Moves the note to the trash and drops it from the index and ack set.
    pub fn delete(&mut self, rel: &str) -> Result<()> {
        // Capture the id before the file moves so the attachment directory it
        // drags along is also treated as our own write.
        let id = self.store.load(rel).ok().map(|note| note.id);
        self.store
            .delete_to_trash(rel)
            .with_context(|| format!("trash note {rel}"))?;
        if let Some(dir) = id.and_then(|id| self.store.attachments_dir(&id)) {
            self.record_write(dir);
        }
        let written = self.store.abs_path(rel);
        self.record_write(written);
        self.index.remove(rel);
        self.acked.remove(rel);
        Ok(())
    }

    /// Moves an abandoned blank note to the trash: only when its body is blank
    /// and it carries no source fields and no color. Returns whether it was
    /// discarded. Notes with any content are kept untouched.
    pub fn discard_empty(&mut self, rel: &str) -> Result<bool> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        let field_empty = |value: &Option<String>| {
            value
                .as_deref()
                .map_or(true, |text| text.trim().is_empty())
        };
        let source_empty = field_empty(&note.source_url)
            && field_empty(&note.source_title)
            && field_empty(&note.source_app);
        if !note.body.trim().is_empty() || !source_empty || note.color.is_some() {
            return Ok(false);
        }

        self.store
            .delete_to_trash(rel)
            .with_context(|| format!("trash empty note {rel}"))?;
        if let Some(dir) = self.store.attachments_dir(&note.id) {
            self.record_write(dir);
        }
        let written = self.store.abs_path(rel);
        self.record_write(written);
        self.index.remove(rel);
        self.acked.remove(rel);
        Ok(true)
    }

    pub fn list_trash(&self) -> Vec<TrashEntryDto> {
        self.store
            .list_trash()
            .into_iter()
            .map(TrashEntryDto::from)
            .collect()
    }

    /// Moves a trashed note back into `notes/`, re-indexing it at its new path.
    pub fn restore(&mut self, trash_name: &str) -> Result<NoteRecord> {
        let rel_path = self
            .store
            .restore(trash_name)
            .with_context(|| format!("restore trashed note {trash_name}"))?;
        let note = self
            .store
            .load(&rel_path)
            .with_context(|| format!("load restored note {rel_path}"))?;
        if let Some(dir) = self.store.attachments_dir(&note.id) {
            self.record_write(dir);
        }
        let written = self.store.abs_path(&rel_path);
        self.record_write(written);
        self.upsert(&rel_path, &note);
        Ok(NoteRecord::new(rel_path, note))
    }

    pub fn purge_entry(&self, trash_name: &str) -> Result<()> {
        self.store
            .purge_entry(trash_name)
            .with_context(|| format!("purge trash entry {trash_name}"))?;
        Ok(())
    }

    pub fn search(&self, q: &str) -> Vec<NoteRecord> {
        self.index
            .search(q, LIST_LIMIT)
            .into_iter()
            .map(NoteRecord::from)
            .collect()
    }

    /// Conflict groups (same front-matter id) followed by content groups
    /// (same normalized hash).
    pub fn duplicates(&self) -> Vec<DuplicateGroup> {
        let mut groups = self.index.find_conflicts_by_id();
        groups.extend(self.index.find_content_duplicates());
        groups
    }

    /// Re-derives category, normalized body and content hash for every file.
    pub fn rebuild_index(&mut self) {
        self.index.rebuild(
            &self.store,
            &|body: &str| classify(body).as_str(),
            &|body: &str| normalize_body(body),
            &|body: &str| content_hash(body),
        );
    }

    /// Remembers an absolute path this process just wrote or moved, dropping
    /// stale entries so the map does not grow without bound.
    fn record_write(&mut self, path: PathBuf) {
        self.prune_self_writes();
        self.self_writes.insert(path, Instant::now());
    }

    fn prune_self_writes(&mut self) {
        self.self_writes
            .retain(|_, at| at.elapsed() <= SELF_WRITE_TTL);
    }

    /// True when every non-empty path was written by this process within
    /// [`SELF_WRITE_TTL`]. Duplicate paths count once (an overwrite on Windows
    /// reports the target both as removed and as modified). Entries are consumed
    /// only when every unique path matches, so a later identical (external)
    /// event is no longer suppressed while a partial batch consumes nothing.
    pub fn is_self_write(&mut self, paths: &[PathBuf]) -> bool {
        self.prune_self_writes();
        let unique: HashSet<&PathBuf> = paths
            .iter()
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        if unique.is_empty() {
            return false;
        }
        if !unique.iter().all(|path| self.self_writes.contains_key(*path)) {
            return false;
        }
        for path in unique {
            self.self_writes.remove(path);
        }
        true
    }

    fn upsert(&mut self, rel: &str, note: &Note) {
        let category = classify(&note.body).as_str();
        let norm_body = normalize_body(&note.body);
        let hash = content_hash(&note.body);
        self.index.upsert(rel, note, category, &norm_body, &hash);
    }
}

impl From<IndexedNote> for NoteRecord {
    fn from(indexed: IndexedNote) -> Self {
        NoteRecord {
            body: indexed.note.body.clone(),
            rel_path: indexed.rel_path,
            note: indexed.note,
            category: indexed.category,
        }
    }
}

impl From<TrashEntry> for TrashEntryDto {
    fn from(entry: TrashEntry) -> Self {
        TrashEntryDto {
            trash_name: entry.trash_name,
            deleted_at: DateTime::<Local>::from(entry.deleted_at).to_rfc3339(),
            note: entry.note,
        }
    }
}

impl NoteRecord {
    fn new(rel_path: String, note: Note) -> Self {
        Self {
            body: note.body.clone(),
            category: classify(&note.body).as_str().to_owned(),
            rel_path,
            note,
        }
    }
}

fn now_rfc3339() -> String {
    Local::now().to_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(dir: &std::path::Path) -> Core {
        Core::open(dir, &dir.join("index.sqlite")).unwrap()
    }

    #[test]
    fn create_save_list_delete_flow() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        let saved = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: "ghp_abcdefghijklmnopqrstuvwx1234567890".into(),
                    source_title: Some("GitHub".into()),
                    source_url: None,
                    source_app: None,
                    color: None,
                },
            )
            .unwrap();
        assert_eq!(saved.record.category, "secret");
        assert_eq!(c.list().len(), 1);
        c.delete(&rec.rel_path).unwrap();
        assert!(c.list().is_empty());
    }

    #[test]
    fn create_records_captured_source() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c
            .create(
                None,
                Some(CapturedSource {
                    title: "GitHub · Settings".into(),
                    app: "chrome.exe".into(),
                }),
            )
            .unwrap();
        assert_eq!(rec.note.source_title.as_deref(), Some("GitHub · Settings"));
        assert_eq!(rec.note.source_app.as_deref(), Some("chrome.exe"));

        // Empty captured fields are dropped rather than stored as "".
        let plain = c.create(None, Some(CapturedSource::default())).unwrap();
        assert_eq!(plain.note.source_title, None);
        assert_eq!(plain.note.source_app, None);
    }

    #[test]
    fn duplicate_prompt_once_then_ack_silences() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let a = c.create(None, None).unwrap();
        c.save(
            &a.rel_path,
            NotePatch {
                body: "same".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let b = c.create(None, None).unwrap();
        let first = c
            .save(
                &b.rel_path,
                NotePatch {
                    body: "same".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(first.duplicate.is_some());
        c.ack(&b.rel_path);
        let second = c
            .save(
                &b.rel_path,
                NotePatch {
                    body: "same".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(second.duplicate.is_none());
    }

    #[test]
    fn empty_body_is_not_persisted() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        let r = c.save(&rec.rel_path, NotePatch::default()).unwrap();
        assert_eq!(r.record.body, "");
        // create already wrote the file; a body-less save must not add another.
        assert_eq!(
            std::fs::read_dir(d.path().join("notes")).unwrap().count(),
            1
        );
    }

    #[test]
    fn source_patch_on_empty_body_is_persisted() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c
            .create(
                None,
                Some(CapturedSource {
                    title: "Old title".into(),
                    app: "chrome.exe".into(),
                }),
            )
            .unwrap();

        // Clearing the source with no body must still hit disk, preserving the
        // (empty) body.
        let cleared = c
            .save(
                &rec.rel_path,
                NotePatch {
                    body: String::new(),
                    source_title: Some(String::new()),
                    source_url: Some(String::new()),
                    source_app: Some(String::new()),
                    color: None,
                },
            )
            .unwrap();
        assert_eq!(cleared.record.body, "");
        assert_eq!(cleared.record.note.source_title.as_deref(), Some(""));
        assert_eq!(cleared.record.note.source_app.as_deref(), Some(""));

        // Reload from disk to prove it persisted rather than only living in memory.
        let reloaded = c.get(&rec.rel_path).unwrap();
        assert_eq!(reloaded.note.source_title.as_deref(), Some(""));
        assert_eq!(reloaded.note.source_app.as_deref(), Some(""));
        assert_eq!(reloaded.body, "");
    }

    #[test]
    fn pasted_images_get_sequential_names() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        let a = c.save_image(&rec.rel_path, vec![1, 2], "png").unwrap();
        let b = c.save_image(&rec.rel_path, vec![3], "png").unwrap();
        assert!(a.ends_with("/img-1.png)"));
        assert!(b.ends_with("/img-2.png)"));
        assert!(
            d.path()
                .join("attachments")
                .join(&rec.note.id)
                .join("img-2.png")
                .exists()
        );
    }

    #[test]
    fn unsupported_image_extension_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        assert!(c.save_image(&rec.rel_path, vec![1], "svg").is_err());
        assert!(!d.path().join("attachments").exists());
    }

    #[test]
    fn scan_counts_markdown_files_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        std::fs::write(d.path().join("notes/a.md"), "x").unwrap();
        std::fs::write(d.path().join("notes/b.md"), "x").unwrap();
        std::fs::write(d.path().join("notes/ignore.txt"), "x").unwrap();
        std::fs::create_dir_all(d.path().join("notes/sub")).unwrap();
        assert_eq!(scan(d.path()).note_count, 2);
        // A missing directory scans as empty rather than failing.
        assert_eq!(scan(&d.path().join("missing")).note_count, 0);
    }

    #[test]
    fn switch_root_rebuilds_index_from_new_store() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let index = first.path().join("index.sqlite");
        let mut c = Core::open(first.path(), &index).unwrap();
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: "old root".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c.list().len(), 1);

        // The new root already has a note, as after a 网盘 sync or a migration.
        let store = NoteStore::new(second.path().to_path_buf());
        let n = Note {
            id: "02J".into(),
            created: "t".into(),
            updated: "t".into(),
            body: "new root".into(),
            ..Default::default()
        };
        store.save("notes/02J.md", &n).unwrap();

        c.switch_root(second.path(), &index).unwrap();
        let listed = c.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].body, "new root");
        assert_eq!(c.search("new").len(), 1); // index rebuilt, not stale
        assert!(c.search("old").is_empty());
    }

    #[test]
    fn discard_empty_trashes_a_blank_note() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        // An empty save is a no-op, leaving the file created by `create`.
        c.save(&rec.rel_path, NotePatch::default()).unwrap();

        assert!(c.discard_empty(&rec.rel_path).unwrap());
        assert!(c.list().is_empty());
        assert!(!d.path().join(&rec.rel_path).exists());
        assert_eq!(c.list_trash().len(), 1);
    }

    #[test]
    fn discard_empty_keeps_a_note_with_body() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: "x".into(),
                ..Default::default()
            },
        )
        .unwrap();

        assert!(!c.discard_empty(&rec.rel_path).unwrap());
        assert_eq!(c.list().len(), 1);
        assert!(d.path().join(&rec.rel_path).exists());
    }

    #[test]
    fn save_image_rejects_an_unsafe_note_id() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        let raw = "---\nid: ..\ncreated: t\nupdated: t\n---\n\nx";
        std::fs::write(d.path().join("notes/evil.md"), raw).unwrap();
        let mut c = core(d.path());

        assert!(c.save_image("notes/evil.md", vec![1], "png").is_err());
        assert!(!d.path().join("attachments").exists());
    }

    #[test]
    fn self_writes_are_consumed_once() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: "own write".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let own = d.path().join(&rec.rel_path);
        assert!(c.is_self_write(&[own.clone()]));
        assert!(!c.is_self_write(&[own]));
        assert!(!c.is_self_write(&[d.path().join("notes/foreign.md")]));
    }

    /// A Windows overwrite (temp file + rename) reports both `Remove(target)`
    /// and `Modify(Name(To), target)` for the same path, so the watcher batch
    /// can repeat it. Repeated paths must not consume the record more than once.
    #[test]
    fn self_write_dedupes_repeated_paths() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: "own write".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let own = d.path().join(&rec.rel_path);
        assert!(c.is_self_write(&[own.clone(), own.clone(), own.clone()]));
        assert!(!c.is_self_write(&[own]));
    }

    #[test]
    fn restore_reindexes_and_search_finds_notes() {
        let d = tempfile::tempdir().unwrap();
        let mut c = core(d.path());
        let rec = c.create(None, None).unwrap();
        c.save(
            &rec.rel_path,
            NotePatch {
                body: "sticky note body".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(c.search("sticky").len(), 1);

        c.delete(&rec.rel_path).unwrap();
        assert!(c.search("sticky").is_empty());
        let trash = c.list_trash();
        assert_eq!(trash.len(), 1);
        assert!(trash[0].note.is_some());

        let restored = c.restore(&trash[0].trash_name).unwrap();
        assert_eq!(restored.body, "sticky note body");
        assert_eq!(c.search("sticky").len(), 1);
    }
}
