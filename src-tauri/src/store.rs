use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::ai::config::AI_FILE;
use crate::note::{Note, NoteParseError, parse, serialize};
use crate::vault;

const NOTES_DIR: &str = "notes";
const ATTACHMENTS_DIR: &str = "attachments";
const TRASH_DIR: &str = ".trash";
/// Drop folder for plaintext files written by external tools.
pub(crate) const INBOX_DIR: &str = "inbox";
/// Hidden archive of inbox files that were handled successfully. It lives at
/// the data root (not inside `inbox/`) so the watcher never sees a move and
/// tries to import the archived copy again.
pub(crate) const INBOX_ARCHIVE_DIR: &str = ".inbox-archive";
/// Hidden per-note version archive. It sits at the data root, outside every
/// scanned directory, so writing a snapshot never triggers an index rebuild and
/// no snapshot is ever listed or searched as a note.
pub(crate) const HISTORY_DIR: &str = ".history";
/// Sidecar directory holding each trashed note's deletion timestamp. Kept out
/// of `.trash/` (so it is never listed as a note) and independent of the note
/// file's mtime, which a read-only attribute / sync client can prevent us from
/// rewriting.
const TRASH_META_DIR: &str = ".trash-meta";

/// Whether `id` is safe to use as a single path component under
/// `attachments/`: non-empty, at most 64 chars, ASCII alphanumeric/`_`/`-`.
/// The charset rejects `.`, `..`, separators and drive prefixes, so a
/// hand-edited or synced front-matter `id` can never escape the store.
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// Windows reserved device basenames (case-insensitive, with or without extension).
fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Whether `name` is safe as a single file name inside a store subdirectory.
/// Rejects empty names, `.`/`..`, path/drive/stream separators, control chars,
/// trailing dots/spaces (which Win32 normalizes away), and Windows device names.
fn is_safe_single_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.ends_with('.')
        && !name.ends_with(' ')
        && !name
            .chars()
            .any(|ch| matches!(ch, '/' | '\\' | ':' | '\0') || ch.is_control())
        && !is_windows_reserved_name(name)
}

fn is_safe_attachment_name(name: &str) -> bool {
    is_safe_single_name(name)
}

pub(crate) fn is_safe_note_filename(name: &str) -> bool {
    is_safe_single_name(name) && name.len() > 3 && name.ends_with(".md")
}

/// A note read from disk together with its store-relative path.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedNote {
    pub rel_path: String,
    pub note: Note,
}

/// A `notes/*.md` file that could not be read or parsed.
#[derive(Clone, Debug, PartialEq)]
pub struct SkippedFile {
    pub rel_path: String,
    pub reason: String,
}

/// One entry of `.trash`: the file name to pass back to `restore`/`purge_entry`,
/// the parsed note (if it is still valid) and the deletion time (the trashed
/// file's mtime, stamped by `delete_to_trash`).
#[derive(Clone, Debug)]
pub struct TrashEntry {
    pub trash_name: String,
    pub note: Option<Note>,
    pub deleted_at: SystemTime,
    /// False when no trustworthy deletion stamp exists (legacy entry or the
    /// stamp write failed). Automatic retention must never purge such entries.
    pub deletion_time_known: bool,
}

/// One snapshot under `.history/{id}/`: the file name to pass back to
/// `read_history`/`purge_history_entry`, when it was captured and its size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryVersion {
    pub name: String,
    pub captured_at: SystemTime,
    pub size: u64,
}

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Parse(NoteParseError),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(err) => write!(f, "store io error: {err}"),
            StoreError::Parse(err) => write!(f, "store parse error: {err}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Io(err) => Some(err),
            StoreError::Parse(err) => Some(err),
        }
    }
}

impl From<io::Error> for StoreError {
    fn from(err: io::Error) -> Self {
        StoreError::Io(err)
    }
}

impl StoreError {
    /// True only for an actual "file does not exist" error. Invalid paths stay
    /// errors, so callers can treat a missing note as already deleted without
    /// also swallowing bad input.
    pub fn is_not_found(&self) -> bool {
        matches!(self, StoreError::Io(err) if err.kind() == io::ErrorKind::NotFound)
    }
}

impl From<NoteParseError> for StoreError {
    fn from(err: NoteParseError) -> Self {
        StoreError::Parse(err)
    }
}

/// How a filesystem-watcher path should be reconciled against the index.
pub(crate) enum WatchPath {
    /// A direct `notes/*.md` child that can be reconciled on its own.
    Note(String),
    /// Not a note (attachments, inbox, unrelated files): leave the index alone.
    Unrelated,
    /// A directory or nested path whose changed children are unknown.
    Rescan,
}

/// File-backed note store rooted at a data directory:
/// `notes/` for note files, `attachments/{id}/` for per-note attachments, `.trash/` for deleted notes.
#[derive(Clone, Debug)]
pub struct NoteStore {
    root: PathBuf,
}

impl NoteStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Data root this store reads from and writes to.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn notes_dir(&self) -> PathBuf {
        self.root.join(NOTES_DIR)
    }

    fn attachments_root(&self) -> PathBuf {
        self.root.join(ATTACHMENTS_DIR)
    }

    /// Directory external tools drop plaintext files into.
    pub fn inbox_dir(&self) -> PathBuf {
        self.root.join(INBOX_DIR)
    }

    /// Hidden directory that keeps successfully handled inbox files.
    pub fn inbox_archive_dir(&self) -> PathBuf {
        self.root.join(INBOX_ARCHIVE_DIR)
    }

    /// Moves one handled inbox file into the archive, never overwriting an
    /// archived file with the same name (a `-YYYYMMDD-HHMMSS` suffix is added).
    ///
    /// Only a direct child of `inbox/` is accepted, so a caller cannot use this
    /// to move arbitrary files on disk.
    pub fn archive_inbox_file(&self, source: &Path) -> Result<PathBuf, StoreError> {
        let inbox = self.inbox_dir();
        if source.parent() != Some(inbox.as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not an inbox file: {}", source.display()),
            )
            .into());
        }
        if !source.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not an inbox file: {}", source.display()),
            )
            .into());
        }

        let archive = self.inbox_archive_dir();
        std::fs::create_dir_all(&archive)?;
        let file_name = source.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid inbox path: {}", source.display()),
            )
        })?;
        let destination = unique_target(&archive, file_name);
        crate::fsutil::rename_with_retry(source, &destination)?;
        Ok(destination)
    }

    /// Directory holding one note's attachments: `attachments/{id}/`.
    /// `None` when `id` is not a safe single path component, so callers must
    /// treat an untrusted id as "no attachment action" rather than join it.
    pub fn attachments_dir(&self, id: &str) -> Option<PathBuf> {
        is_safe_id(id).then(|| self.attachments_root().join(id))
    }

    /// Path of one attachment inside `attachments/{id}/`. `name` is untrusted
    /// (it comes from note Markdown), so only a single safe path component is
    /// accepted; anything with separators or `..` yields `None`.
    pub fn attachment_file(&self, id: &str, name: &str) -> Option<PathBuf> {
        if !is_safe_attachment_name(name) {
            return None;
        }
        self.attachments_dir(id).map(|dir| dir.join(name))
    }

    /// Absolute path of a store-relative note path.
    pub fn abs_path(&self, rel: &str) -> PathBuf {
        self.resolve_note_path(rel)
            .unwrap_or_else(|_| self.notes_dir().join("invalid.md"))
    }

    /// What a filesystem-watcher path means to the note index.
    pub(crate) fn classify_watch_path(&self, path: &Path) -> WatchPath {
        let notes = self.notes_dir();
        let canonical_notes = std::fs::canonicalize(&notes).unwrap_or_else(|_| notes.clone());
        let canonical_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        // Only events under `notes/` can affect the note index. Directory
        // events in `attachments/` or `inbox/` used to trigger a full rebuild
        // (and hold the global Core lock while parsing the whole library).
        let inside_notes = path == notes.as_path()
            || canonical_path == canonical_notes
            || path.starts_with(&notes)
            || canonical_path.starts_with(&canonical_notes);
        if !inside_notes {
            return WatchPath::Unrelated;
        }
        if path.is_dir() {
            return WatchPath::Rescan;
        }
        let Some(parent) = path.parent() else {
            return WatchPath::Unrelated;
        };
        let canonical_parent =
            std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        if parent == notes || canonical_parent == canonical_notes {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                return WatchPath::Unrelated;
            };
            if name.ends_with(".md") && is_safe_note_filename(name) {
                return WatchPath::Note(format!("{NOTES_DIR}/{name}"));
            }
            return WatchPath::Unrelated;
        }
        // A nested path inside notes/ cannot be mapped to one flat note file;
        // fall back to a full reconciliation.
        WatchPath::Rescan
    }

    /// Resolves a store-relative note path strictly within `notes/<file>.md`.
    fn resolve_note_path(&self, rel: &str) -> Result<PathBuf, StoreError> {
        let Some(file_name) = rel.strip_prefix("notes/") else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid note path: {rel}"),
            )
            .into());
        };
        if !is_safe_note_filename(file_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid note path: {rel}"),
            )
            .into());
        }
        Ok(self.notes_dir().join(file_name))
    }

    /// Resolves a trash entry strictly within `.trash/<single-file>`.
    fn resolve_trash_path(&self, trash_name: &str) -> Result<PathBuf, StoreError> {
        if !is_safe_single_name(trash_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid trash name: {trash_name}"),
            )
            .into());
        }
        Ok(self.trash_dir().join(trash_name))
    }

    fn trash_dir(&self) -> PathBuf {
        self.root.join(TRASH_DIR)
    }

    fn trash_stamp_path(&self, trash_name: &str) -> Option<PathBuf> {
        is_safe_single_name(trash_name).then(|| {
            self.root
                .join(TRASH_META_DIR)
                .join(format!("{trash_name}.deleted"))
        })
    }

    /// Remembers when a note entered the trash, independent of file mtime.
    fn write_trash_stamp(&self, trash_name: &str) -> io::Result<()> {
        let path = self
            .trash_stamp_path(trash_name)
            .ok_or_else(|| invalid_input(format!("invalid trash name: {trash_name}")))?;
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|delta| delta.as_secs())
            .unwrap_or(0);
        crate::fsutil::atomic_write(&path, seconds.to_string().as_bytes())
    }

    fn read_trash_stamp(&self, trash_name: &str) -> Option<SystemTime> {
        let path = self.trash_stamp_path(trash_name)?;
        let raw = std::fs::read_to_string(path).ok()?;
        let seconds: u64 = raw.trim().parse().ok()?;
        Some(UNIX_EPOCH + Duration::from_secs(seconds))
    }

    fn remove_trash_stamp(&self, trash_name: &str) {
        if let Some(path) = self.trash_stamp_path(trash_name) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Relative path a freshly created note is stored at.
    pub fn new_note_path(&self, id: &str) -> String {
        format!("{NOTES_DIR}/{id}.md")
    }

    /// Lists every `notes/*.md` store-relative path, sorted. Only directory
    /// entries are touched: no note file is opened or parsed.
    pub fn note_files(&self) -> Vec<String> {
        let mut files = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.notes_dir()) else {
            return files;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension() != Some(OsStr::new("md")) {
                continue;
            }
            let Some(file_name) = path.file_name() else {
                continue;
            };
            files.push(format!("{NOTES_DIR}/{}", file_name.to_string_lossy()));
        }
        files.sort();
        files
    }

    /// Reads and parses one note listed by [`Self::note_files`]. Unreadable or
    /// unparsable files come back as `SkippedFile` instead of failing the scan.
    pub fn load_for_scan(&self, rel_path: &str) -> Result<LoadedNote, SkippedFile> {
        let path = match self.resolve_note_path(rel_path) {
            Ok(path) => path,
            Err(err) => {
                return Err(SkippedFile {
                    rel_path: rel_path.to_owned(),
                    reason: err.to_string(),
                });
            }
        };
        match std::fs::read(&path) {
            Err(err) => Err(SkippedFile {
                rel_path: rel_path.to_owned(),
                reason: err.to_string(),
            }),
            Ok(bytes) => match String::from_utf8(bytes) {
                Err(_) => Err(SkippedFile {
                    rel_path: rel_path.to_owned(),
                    reason: "invalid UTF-8".into(),
                }),
                Ok(raw) => match parse(&raw) {
                    Ok(note) => Ok(LoadedNote {
                        rel_path: rel_path.to_owned(),
                        note,
                    }),
                    Err(err) => Err(SkippedFile {
                        rel_path: rel_path.to_owned(),
                        reason: err.to_string(),
                    }),
                },
            },
        }
    }

    /// Reads every `notes/*.md`. Unreadable or unparsable files are reported as
    /// `SkippedFile` instead of failing the whole scan.
    pub fn load_all(&self) -> (Vec<LoadedNote>, Vec<SkippedFile>) {
        let mut loaded = Vec::new();
        let mut skipped = Vec::new();

        for rel_path in self.note_files() {
            match self.load_for_scan(&rel_path) {
                Ok(note) => loaded.push(note),
                Err(file) => skipped.push(file),
            }
        }

        (loaded, skipped)
    }

    pub fn load(&self, rel: &str) -> Result<Note, StoreError> {
        let path = self.resolve_note_path(rel)?;
        let raw = std::fs::read_to_string(path)?;
        Ok(parse(&raw)?)
    }

    /// Atomically writes a note: the serialized text goes to `{rel}.{id}.tmp` in the
    /// target directory, then the temp file is renamed over the target.
    pub fn save(&self, rel: &str, note: &Note) -> Result<(), StoreError> {
        let target = self.resolve_note_path(rel)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // A durable temp file plus a tolerant rename: a sync client or
        // antivirus scanner holding the target open must not lose the edit.
        crate::fsutil::atomic_write(&target, serialize(note).as_bytes())?;
        Ok(())
    }

    /// Moves `rel` into `.trash/{filename}` (adding `-{YYYYMMDD-HHMMSS}` on collision).
    /// The note's `attachments/{id}/` follows it only when no other `notes/*.md`
    /// carries the same front-matter id, so conflict copies keep their attachments.
    pub fn delete_to_trash(&self, rel: &str) -> Result<(), StoreError> {
        let source = self.resolve_note_path(rel)?;
        let metadata = std::fs::metadata(&source)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a note file: {rel}"),
            )
            .into());
        }

        let note = std::fs::read_to_string(&source)
            .ok()
            .and_then(|raw| parse(&raw).ok());

        let trash_dir = self.trash_dir();
        std::fs::create_dir_all(&trash_dir)?;

        let file_name = source.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("invalid path: {rel}"))
        })?;
        let destination = unique_target(&trash_dir, file_name);
        crate::fsutil::rename_with_retry(&source, &destination)?;
        let destination_name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // The deletion timestamp is authoritative; mtime is only a display
        // fallback. If the sidecar cannot be written, automatic retention
        // treats the entry as "time unknown" and never purges it.
        if let Err(err) = self.write_trash_stamp(&destination_name) {
            eprintln!("记录回收站删除时间失败（该条目不会被自动清理） {destination_name}: {err}");
        }
        // `rename` preserves the note's last-write mtime; stamp the deletion time
        // so the purge window measures time spent in the trash, not note age.
        // 盖时间戳失败不影响「文件已在回收站」这个事实，best-effort 即可——否则
        // stamp 失败会让 delete_to_trash 返回 Err，Core 跳过索引更新，索引与磁盘不一致。
        let _ = stamp_now(&destination);

        if let Some(note) = &note
            && let Some(attachments) = self.attachments_dir(&note.id)
            // Check the cheap filesystem fact first: most notes have no
            // attachments, and `has_note_with_id` parses every note file.
            && attachments.is_dir()
            && !self.has_note_with_id(&note.id, &source)
        {
            // 用 '.' 分隔 id 与时间戳：is_safe_id 允许 '-'，旧的 "{id}-{ts}" 前缀
            // 匹配会让 id "AB" 误命中 "AB-1" 的附件目录。id 不含 '.'，按 '.' 切分
            // 可精确归属；unique_target 追加的 "-1" 不影响归属判定。
            let desired = format!("{}.{}", note.id, timestamp_suffix());
            let destination = unique_target(&trash_dir, OsStr::new(&desired));
            // 附件迁移 best-effort：失败时便签已安全在回收站，附件留在原处，恢复时
            // 会合并；不让附件失败阻断便签删除与索引更新。
            let _ = crate::fsutil::rename_with_retry(&attachments, &destination);
        }

        Ok(())
    }

    /// Files currently in `.trash`, newest first. Attachment directories kept
    /// beside them are storage internals and are not listed as notes.
    pub fn list_trash(&self) -> Vec<TrashEntry> {
        let mut entries = Vec::new();
        let Ok(read) = std::fs::read_dir(self.trash_dir()) else {
            return entries;
        };

        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(trash_name) = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
            else {
                continue;
            };
            let note = std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| parse(&raw).ok());
            let (deleted_at, deletion_time_known) = match self.read_trash_stamp(&trash_name) {
                Some(stamped) => (stamped, true),
                None => (
                    entry
                        .metadata()
                        .and_then(|metadata| metadata.modified())
                        .unwrap_or(UNIX_EPOCH),
                    false,
                ),
            };
            entries.push(TrashEntry {
                trash_name,
                note,
                deleted_at,
                deletion_time_known,
            });
        }

        entries.sort_by(|a, b| {
            b.deleted_at
                .cmp(&a.deleted_at)
                .then_with(|| a.trash_name.cmp(&b.trash_name))
        });
        entries
    }

    /// Moves a trashed note back to `notes/` (collision: `notes/{stem}-{YYYYMMDD-HHMMSS}.md`)
    /// and moves its attachments back when the target `attachments/{id}/` is absent.
    /// Returns the note's new store-relative path.
    pub fn restore(&self, trash_name: &str) -> Result<String, StoreError> {
        let trashed = self.resolve_trash_path(trash_name)?;
        let metadata = std::fs::metadata(&trashed)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a trashed note file: {trash_name}"),
            )
            .into());
        }

        let note = std::fs::read_to_string(&trashed)
            .ok()
            .and_then(|raw| parse(&raw).ok());

        let notes_dir = self.notes_dir();
        std::fs::create_dir_all(&notes_dir)?;

        let file_name = trashed.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid trash name: {trash_name}"),
            )
        })?;
        let destination = unique_target(&notes_dir, file_name);
        crate::fsutil::rename_with_retry(&trashed, &destination)?;

        // 附件迁回 best-effort：便签已成功恢复，附件失败不应让整个 restore 返回 Err
        // 从而跳过索引重建。目标目录已存在时合并内容（同名用 unique_target 改名）。
        if let Some(note) = &note
            && let Some(target) = self.attachments_dir(&note.id)
            && let Some(trashed_attachments) = self.find_trashed_attachments(&note.id)
        {
            let _ = std::fs::create_dir_all(self.attachments_root());
            if !target.exists() {
                let _ = crate::fsutil::rename_with_retry(&trashed_attachments, &target);
            } else if let Ok(read) = std::fs::read_dir(&trashed_attachments) {
                for entry in read.flatten() {
                    let from = entry.path();
                    if let Some(name) = from.file_name() {
                        let dest = unique_target(&target, name);
                        let _ = crate::fsutil::rename_with_retry(&from, &dest);
                    }
                }
                let _ = std::fs::remove_dir(&trashed_attachments);
            }
        }

        let restored_name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| trash_name.to_owned());
        self.remove_trash_stamp(trash_name);
        Ok(format!("{NOTES_DIR}/{restored_name}"))
    }

    /// Permanently removes one trashed note file and any attachment directory
    /// trashed alongside it. Refuses directories and unsafe names so callers
    /// can never escape `.trash/`.
    pub fn purge_entry(&self, trash_name: &str) -> Result<(), StoreError> {
        let path = self.resolve_trash_path(trash_name)?;
        let metadata = std::fs::metadata(&path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a trashed note file: {trash_name}"),
            )
            .into());
        }

        let note = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| parse(&raw).ok());
        std::fs::remove_file(&path)?;
        self.remove_trash_stamp(trash_name);

        if let Some(note) = note
            && is_safe_id(&note.id)
            // Another trashed copy with the same id may still be restorable and
            // can own the same attachment directory; purging this one must not
            // destroy that copy's images.
            && !self.other_trashed_note_has_id(&note.id, trash_name)
        {
            for attachments in self.trashed_attachment_dirs(&note.id) {
                let _ = std::fs::remove_dir_all(attachments);
            }
        }

        Ok(())
    }

    /// Directory holding one note's snapshots: `.history/{id}/`.
    /// `None` when `id` is not a safe single path component.
    pub fn history_dir(&self, id: &str) -> Option<PathBuf> {
        is_safe_id(id).then(|| self.root.join(HISTORY_DIR).join(id))
    }

    /// Copies the note's current bytes into its history directory, before an
    /// edit overwrites them. Returns the snapshot name, or `None` when there is
    /// no file to copy (a note that has never been written).
    ///
    /// The copy is byte-for-byte on purpose: an encrypted note is snapshotted
    /// as ciphertext, so versions of a locked note stay unreadable on disk and
    /// restoring one goes through the same decryption path as the note itself.
    pub fn snapshot_note(&self, rel: &str, id: &str) -> Result<Option<String>, StoreError> {
        let source = self.resolve_note_path(rel)?;
        let Ok(bytes) = std::fs::read(&source) else {
            return Ok(None);
        };
        let dir = self
            .history_dir(id)
            .ok_or_else(|| invalid_input(format!("invalid note id: {id}")))?;
        std::fs::create_dir_all(&dir)?;
        let destination = history_target(&dir, &history_stamp());
        crate::fsutil::atomic_write(&destination, &bytes)?;
        Ok(destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()))
    }

    /// Snapshots of one note, newest first.
    pub fn list_history(&self, id: &str) -> Vec<HistoryVersion> {
        let Some(dir) = self.history_dir(id) else {
            return Vec::new();
        };
        let Ok(read) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut versions: Vec<HistoryVersion> = read
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".md") || !is_safe_note_filename(&name) {
                    return None;
                }
                let metadata = entry.metadata().ok()?;
                if !metadata.is_file() {
                    return None;
                }
                Some(HistoryVersion {
                    name,
                    captured_at: metadata.modified().unwrap_or(UNIX_EPOCH),
                    size: metadata.len(),
                })
            })
            .collect();
        // Newest first. The stamp alone is not enough: several saves can land in
        // the same millisecond, and those share a stamp, so the tie has to come
        // from the `~NNN` counter instead of from raw string order (where `~`
        // sorts before `.` and the group would come back reversed).
        versions.sort_by(|a, b| {
            history_sort_key(&b.name)
                .cmp(&history_sort_key(&a.name))
                .then_with(|| b.name.cmp(&a.name))
        });
        versions
    }

    /// Parses one snapshot.
    pub fn read_history(&self, id: &str, name: &str) -> Result<Note, StoreError> {
        let path = self.resolve_history_path(id, name)?;
        Ok(parse(&std::fs::read_to_string(path)?)?)
    }

    /// Rewrites one snapshot in place (used to re-encrypt a plaintext version
    /// after the current note itself is encrypted). Atomic so a crash never
    /// leaves a half-written version behind.
    pub fn save_history_note(&self, id: &str, name: &str, note: &Note) -> Result<(), StoreError> {
        let path = self.resolve_history_path(id, name)?;
        crate::fsutil::atomic_write(&path, serialize(note).as_bytes())?;
        Ok(())
    }

    /// Removes one snapshot file.
    pub fn purge_history_entry(&self, id: &str, name: &str) -> Result<(), StoreError> {
        std::fs::remove_file(self.resolve_history_path(id, name)?)?;
        Ok(())
    }

    /// Drops every snapshot of one note; returns how many files went.
    pub fn clear_history(&self, id: &str) -> usize {
        let Some(dir) = self.history_dir(id) else {
            return 0;
        };
        let Ok(read) = std::fs::read_dir(&dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in read.flatten() {
            if !entry.file_name().to_string_lossy().ends_with(".md") {
                continue;
            }
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        if removed > 0 {
            let _ = std::fs::remove_dir(&dir);
        }
        removed
    }

    /// Enforces the retention limits on `.history`, returning how many files
    /// were removed: at most `per_note` versions per note, nothing older than
    /// `max_age_days` (0 disables the age rule), and at most `max_total_bytes`
    /// in total, oldest first.
    pub fn prune_history(&self, per_note: usize, max_age_days: u64, max_total_bytes: u64) -> usize {
        let Ok(notes) = std::fs::read_dir(self.root.join(HISTORY_DIR)) else {
            return 0;
        };
        let mut by_note: HashMap<String, Vec<HistoryVersion>> = HashMap::new();
        for entry in notes.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let versions = self.list_history(&id);
            if !versions.is_empty() {
                by_note.insert(id, versions);
            }
        }

        let mut doomed: Vec<(String, String)> = Vec::new();
        let mut retained: Vec<(String, HistoryVersion)> = Vec::new();
        // Newest version per note, protected from the byte budget: the point
        // of a byte cap is to drop the oldest history, never the latest undo.
        let mut newest: HashSet<(String, String)> = HashSet::new();
        for (id, versions) in by_note {
            for (index, version) in versions.into_iter().enumerate() {
                if index == 0 && per_note > 0 {
                    newest.insert((id.clone(), version.name.clone()));
                }
                if index >= per_note {
                    doomed.push((id.clone(), version.name));
                } else {
                    retained.push((id.clone(), version));
                }
            }
        }

        let cutoff = (max_age_days > 0).then(|| {
            SystemTime::now()
                .checked_sub(Duration::from_secs(max_age_days.saturating_mul(86_400)))
                .unwrap_or(UNIX_EPOCH)
        });
        let mut within_age: Vec<(String, HistoryVersion)> = Vec::new();
        for (id, version) in retained {
            if cutoff.is_some_and(|cutoff| version.captured_at < cutoff) {
                doomed.push((id, version.name));
            } else {
                within_age.push((id, version));
            }
        }

        // Evict OLDEST first until the retained set fits the budget. The old
        // logic accumulated newest-first and skipped an over-budget entry,
        // which could delete a recent version while keeping an older, smaller
        // one from the same note.
        within_age.sort_by_key(|entry| entry.1.captured_at);
        let mut total: u64 = within_age.iter().map(|(_, version)| version.size).sum();
        for (id, version) in within_age {
            if total <= max_total_bytes {
                break;
            }
            if newest.contains(&(id.clone(), version.name.clone())) {
                continue;
            }
            doomed.push((id, version.name));
            total = total.saturating_sub(version.size);
        }

        let mut removed = 0;
        for (id, name) in doomed {
            if self.purge_history_entry(&id, &name).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    fn resolve_history_path(&self, id: &str, name: &str) -> Result<PathBuf, StoreError> {
        if !is_safe_note_filename(name) {
            return Err(invalid_input(format!("invalid history name: {name}")).into());
        }
        let dir = self
            .history_dir(id)
            .ok_or_else(|| invalid_input(format!("invalid note id: {id}")))?;
        Ok(dir.join(name))
    }

    /// Whether `notes/` exists as a directory.
    ///
    /// A missing `notes/` is an empty library on a first run, but it can also
    /// mean the whole data folder is temporarily unavailable (an unmounted
    /// cloud drive). Callers use this to avoid treating "the directory is not
    /// there right now" as "every note was deleted".
    pub fn notes_dir_exists(&self) -> bool {
        self.notes_dir().is_dir()
    }

    /// Whether `notes/` can be listed right now.
    ///
    /// A missing directory means "an empty library" and is fine. A directory
    /// that exists but cannot be read (permissions, a cloud mount that went
    /// away, a path that is no longer a directory) must not be treated as
    /// empty: rebuilding the index from that scan would look exactly like
    /// "every note was deleted".
    pub fn notes_dir_readable(&self) -> bool {
        match std::fs::read_dir(self.notes_dir()) {
            Ok(_) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    }

    pub fn count_notes(&self) -> usize {
        std::fs::read_dir(self.notes_dir())
            .map(|read| {
                read.flatten()
                    .filter(|entry| {
                        let path = entry.path();
                        path.is_file() && path.extension() == Some(OsStr::new("md"))
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    /// Copies `notes/` and `attachments/` under `target` for data-directory
    /// migration. Existing target files are never overwritten and are skipped.
    /// Returns the number of files copied.
    pub fn copy_store_to(&self, target: &Path) -> Result<usize, StoreError> {
        let mut copied = 0;
        copy_tree(&self.notes_dir(), &target.join(NOTES_DIR), &mut copied)?;
        copy_tree(
            &self.attachments_root(),
            &target.join(ATTACHMENTS_DIR),
            &mut copied,
        )?;
        // Pending external input follows the data directory too; otherwise a
        // migration would silently leave files the user already dropped off.
        copy_tree(&self.inbox_dir(), &target.join(INBOX_DIR), &mut copied)?;
        // The trash travels too: a migration that silently empties the recovery
        // window loses notes the user could still have restored.
        copy_tree(&self.trash_dir(), &target.join(TRASH_DIR), &mut copied)?;
        copy_tree(
            &self.root.join(TRASH_META_DIR),
            &target.join(TRASH_META_DIR),
            &mut copied,
        )?;
        // Version history follows as well: it is the other recovery window, and
        // leaving it behind would silently start every note's history over.
        copy_tree(
            &self.root.join(HISTORY_DIR),
            &target.join(HISTORY_DIR),
            &mut copied,
        )?;
        // The vault configuration travels with its notes: without it, copied
        // ciphertext could never be decrypted in the new directory.
        copy_vault_configs(&self.root, target, &mut copied)?;
        // The encrypted AI key file follows the notes too; it is only usable
        // with the vault configuration above.
        copy_ai_key_file(&self.root, target, &mut copied)?;
        // The vault identity/generation is part of the state: without it the
        // migrated directory could accept an old rolled-back config copy.
        let vault_meta = self.root.join(".vault-meta.json");
        let vault_meta_target = target.join(".vault-meta.json");
        if vault_meta.is_file() && !vault_meta_target.exists() {
            crate::fsutil::atomic_copy(&vault_meta, &vault_meta_target)?;
            copied += 1;
        }
        Ok(copied)
    }

    /// Whether `target` already holds a different vault configuration.
    ///
    /// Copying encrypted notes into a directory whose `vault.json` holds a
    /// different master key produces ciphertext that can never be decrypted
    /// again, with no warning. The migration refuses that case instead.
    pub fn has_foreign_vault(&self, target: &Path) -> Result<bool, StoreError> {
        let source = vault::file::find_configs(&self.root);
        let destination = vault::file::find_configs(target);
        if source.is_empty() || destination.is_empty() {
            return Ok(false);
        }
        // A config that cannot be read right now must not be treated as "no
        // config": that would let ciphertext be copied next to another vault's
        // key and make it permanently unreadable.
        let mut source_keys: Vec<Vec<u8>> = Vec::with_capacity(source.len());
        for path in &source {
            source_keys.push(std::fs::read(path)?);
        }
        let mut destination_keys: Vec<Vec<u8>> = Vec::with_capacity(destination.len());
        for path in &destination {
            destination_keys.push(std::fs::read(path)?);
        }
        source_keys.sort();
        destination_keys.sort();
        Ok(source_keys != destination_keys)
    }

    fn has_note_with_id(&self, id: &str, excluded: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(self.notes_dir()) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if path == excluded || path.extension() != Some(OsStr::new("md")) {
                return false;
            }
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| parse(&raw).ok())
                .is_some_and(|note| note.id == id)
        })
    }

    /// Whether another file in `.trash` still carries `id`.
    pub(crate) fn other_trashed_note_has_id(&self, id: &str, excluded: &str) -> bool {
        let Ok(entries) = std::fs::read_dir(self.trash_dir()) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return false;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if name == excluded {
                return false;
            }
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|raw| parse(&raw).ok())
                .is_some_and(|note| note.id == id)
        })
    }

    fn trashed_attachment_dirs(&self, id: &str) -> Vec<PathBuf> {
        let legacy_prefix = format!("{id}-");
        let Ok(read) = std::fs::read_dir(self.trash_dir()) else {
            return Vec::new();
        };
        read.flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    .then(|| {
                        let name = path.file_name()?.to_string_lossy();
                        // 新命名 "{id}.{timestamp}"：id 不含 '.'，按首个 '.' 切分精确匹配，
                        // 避免 id "AB" 误命中 "AB-1.2026..."（is_safe_id 允许 '-'）。
                        if let Some((prefix, _)) = name.split_once('.')
                            && prefix == id
                        {
                            return Some(());
                        }
                        // 兼容旧命名 "{id}-{timestamp}"：时间戳是 "YYYYMMDD-HHMMSS"，
                        // 必须整段只由数字和 '-' 组成，否则 id "AB" 会把新格式的
                        // "AB-1.2026..."（id 为 "AB-1"）也认成自己的附件目录。
                        if let Some(rest) = name.strip_prefix(&legacy_prefix)
                            && rest.len() >= 8
                            && rest.starts_with(|c: char| c.is_ascii_digit())
                            && rest.chars().all(|c| c.is_ascii_digit() || c == '-')
                        {
                            return Some(());
                        }
                        None
                    })
                    // `then` 给出 `Option<Option<()>>`：必须再展平，否则任何目录都算
                    // 命中，清理一条便签会把所有便签的回收站附件一起删掉。
                    .flatten()
                    .is_some()
            })
            .collect()
    }

    fn find_trashed_attachments(&self, id: &str) -> Option<PathBuf> {
        // Names carry a full UTC date, so "newest" is a correct lexicographic pick.
        self.trashed_attachment_dirs(id).into_iter().max()
    }
}

/// A fixed-width UTC stamp for a snapshot file name, e.g.
/// `2026-12-15T10-15-30-123Z`. Colons and the dot are replaced so the name is a
/// plain file name on every platform, and the width keeps name order equal to
/// capture order.
fn history_stamp() -> String {
    crate::core::time::now_rfc3339().replace([':', '.'], "-")
}

/// Destination for a new snapshot inside `dir`: `{stamp}.md`, then
/// `{stamp}~001.md`, `{stamp}~002.md`… for further saves within the same
/// millisecond.
///
/// The counter is fixed-width and separated by `~` so that
/// [`history_sort_key`] can read it back; `unique_target`'s date suffix cannot
/// be parsed apart from the stamp, which made the two save orders disagree.
fn history_target(dir: &Path, stamp: &str) -> PathBuf {
    let first = dir.join(format!("{stamp}.md"));
    if !first.exists() {
        return first;
    }
    for counter in 1u32.. {
        let candidate = dir.join(format!("{stamp}~{counter:03}.md"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("the counter space is wide enough for any note's history")
}

/// Sort key for a snapshot name: `(stamp, counter)`, where the counter is 0 for
/// a name written in the first millisecond and `1..` for later saves that
/// collided with it.
fn history_sort_key(name: &str) -> (&str, u32) {
    let stem = name.strip_suffix(".md").unwrap_or(name);
    match stem.rsplit_once('~') {
        Some((stamp, counter)) => (stamp, counter.parse().unwrap_or(0)),
        None => (stem, 0),
    }
}

/// An `InvalidInput` store error, used where a caller-supplied id or file name
/// would otherwise escape the directory it belongs to.
fn invalid_input(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Sets a just-trashed path's mtime to now, the "deleted at" timestamp that
/// `list_trash` reports as the deletion time.
fn stamp_now(path: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .set_modified(SystemTime::now())
}

/// Returns `dir/desired`, or a date-suffixed variant if that name is taken.
fn unique_target(dir: &Path, desired: &OsStr) -> PathBuf {
    let candidate = dir.join(desired);
    if !candidate.exists() {
        return candidate;
    }

    let desired = Path::new(desired);
    let stem = desired
        .file_stem()
        .unwrap_or(desired.as_os_str())
        .to_string_lossy()
        .into_owned();
    let extension = desired
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned());

    for attempt in 0u64.. {
        let suffix = if attempt == 0 {
            timestamp_suffix()
        } else {
            format!("{}-{attempt}", timestamp_suffix())
        };
        let name = match &extension {
            Some(extension) => format!("{stem}-{suffix}.{extension}"),
            None => format!("{stem}-{suffix}"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }

    unreachable!("unique_target exhausts at most one candidate per millisecond");
}

/// A UTC `YYYYMMDD-HHMMSS` suffix for collision-avoiding names.
///
/// The old form carried only the time of day: the same second on different days
/// produced the same suffix, and recovery's "newest copy" pick compares these
/// names lexicographically, which orders across a day boundary wrongly.
fn timestamp_suffix() -> String {
    let total = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let (year, month, day) = civil_from_days((total / 86_400) as i64);
    let seconds = total % 86_400;
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60
    )
}

/// Converts days since 1970-01-01 to a proleptic Gregorian `(year, month, day)`.
///
/// Walking month by month keeps the arithmetic readable and needs no date
/// crate; it runs once per name collision, not per note.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let mut year = 1970i64;
    let mut remaining = days;
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let length = if leap { 366 } else { 365 };
        if remaining < length {
            break;
        }
        remaining -= length;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_lengths = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1u32;
    for length in month_lengths {
        if remaining < length {
            break;
        }
        remaining -= length;
        month += 1;
    }
    (year, month, (remaining + 1) as u32)
}

fn copy_tree(source: &Path, target: &Path, copied: &mut usize) -> io::Result<()> {
    let read = match std::fs::read_dir(source) {
        Ok(read) => read,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };

    for entry in read {
        let entry = entry?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        let file_type = entry.file_type()?;

        if file_type.is_dir() {
            std::fs::create_dir_all(&to)?;
            copy_tree(&from, &to, copied)?;
        } else if file_type.is_file() && !to.exists() {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // Atomic: a crash mid-copy must not leave a truncated file that
            // the next attempt would then skip (`!to.exists()`).
            crate::fsutil::atomic_copy(&from, &to)?;
            // Keep the source mtime: retention/capture timestamps for
            // `.trash` and `.history` are derived from it, and a migration
            // must not reset every version to "just now".
            if let Ok(modified) = std::fs::metadata(&from).and_then(|meta| meta.modified())
                && let Ok(file) = std::fs::OpenOptions::new().write(true).open(&to)
            {
                let _ = file.set_times(std::fs::FileTimes::new().set_modified(modified));
            }
            *copied += 1;
        }
    }

    Ok(())
}

/// Copies `vault*.json` files at a store root into `target`, never
/// overwriting an existing copy.
fn copy_vault_configs(source: &Path, target: &Path, copied: &mut usize) -> io::Result<()> {
    let read = match std::fs::read_dir(source) {
        Ok(read) => read,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };

    for entry in read {
        let entry = entry?;
        let path = entry.path();
        let is_vault_json = entry.file_type()?.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("vault") && name.ends_with(".json"));
        if !is_vault_json {
            continue;
        }
        let destination = target.join(entry.file_name());
        if destination.exists() {
            continue;
        }
        crate::fsutil::atomic_copy(&path, &destination)?;
        *copied += 1;
    }

    Ok(())
}

/// Copies the encrypted AI key file at the store root into `target`, never
/// overwriting an existing copy (same rule as the vault configuration).
fn copy_ai_key_file(source: &Path, target: &Path, copied: &mut usize) -> io::Result<()> {
    let from = source.join(AI_FILE);
    let to = target.join(AI_FILE);
    if !from.is_file() || to.exists() {
        return Ok(());
    }
    crate::fsutil::atomic_copy(&from, &to)?;
    *copied += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Note;

    #[test]
    fn is_safe_id_accepts_ulids_and_rejects_traversal() {
        assert!(is_safe_id("01JBX9Z6Q4YV7N8M3K2P1R0S5T"));
        assert!(is_safe_id("hello_world-123"));
        for bad in ["", ".", "..", "../x", r"C:\x", "a/b", "a b", "a.b", "é"] {
            assert!(!is_safe_id(bad), "expected {bad:?} to be rejected");
        }
    }

    /// Several saves inside one millisecond share a stamp, so the `~NNN` counter
    /// is what orders them. Sorting the raw names would put the whole group back
    /// to front-to-back (`~` sorts before `.`), which made retention keep the
    /// oldest bodies.
    #[test]
    fn same_millisecond_snapshots_list_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = NoteStore::new(dir.path().to_path_buf());
        let history = dir.path().join(HISTORY_DIR).join("01J1");
        std::fs::create_dir_all(&history).unwrap();
        let stamp = "2026-12-16T10-00-00-000Z";
        std::fs::write(history.join(format!("{stamp}.md")), "v0").unwrap();
        for counter in 1..=4 {
            std::fs::write(history.join(format!("{stamp}~{counter:03}.md")), "v").unwrap();
        }

        let names: Vec<String> = store
            .list_history("01J1")
            .into_iter()
            .map(|version| version.name)
            .collect();
        let expected: Vec<String> = (0..=4)
            .rev()
            .map(|counter| match counter {
                0 => format!("{stamp}.md"),
                counter => format!("{stamp}~{counter:03}.md"),
            })
            .collect();
        assert_eq!(names, expected);
    }

    /// A name that collides with an existing snapshot gets a counter that
    /// [`history_sort_key`] can read back.
    #[test]
    fn history_target_counts_collisions_in_a_parsable_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = "2026-12-16T10-00-00-000Z";
        let first = history_target(dir.path(), stamp);
        assert_eq!(
            first.file_name().unwrap(),
            OsStr::new("2026-12-16T10-00-00-000Z.md")
        );
        std::fs::write(&first, "a").unwrap();
        let second = history_target(dir.path(), stamp);
        assert_eq!(
            second.file_name().unwrap(),
            OsStr::new("2026-12-16T10-00-00-000Z~001.md")
        );
        assert!(
            history_sort_key("2026-12-16T10-00-00-000Z.md")
                < history_sort_key("2026-12-16T10-00-00-000Z~001.md")
        );
    }

    #[test]
    fn attachment_file_rejects_traversal_names() {
        let store = NoteStore::new(std::path::PathBuf::from("root"));
        let expected = std::path::Path::new("root").join("attachments/01J1/img-1.png");
        assert_eq!(store.attachment_file("01J1", "img-1.png"), Some(expected));
        // Synced names may contain non-ASCII; only separators and dot names are
        // dangerous.
        assert!(store.attachment_file("01J1", "图 1.png").is_some());
        for bad in ["", ".", "..", "../x.png", r"..\x.png", "a/b.png", "C:x"] {
            assert!(
                store.attachment_file("01J1", bad).is_none(),
                "expected {bad:?} to be rejected"
            );
        }
        // An unsafe note id yields no path even with a safe name.
        assert!(store.attachment_file("..", "img-1.png").is_none());
    }

    #[test]
    fn trash_with_traversal_id_leaves_store_intact() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        let raw = "---\nid: ..\ncreated: t\nupdated: t\n---\n\nx";
        std::fs::write(dir.path().join("notes/evil.md"), raw).unwrap();

        s.delete_to_trash("notes/evil.md").unwrap();

        // An unsafe id must not turn `attachments/..` (the data root) into a
        // rename target: the notes directory and root survive, the note is trashed.
        assert!(dir.path().join("notes").exists());
        assert!(dir.path().join(".trash/evil.md").exists());
        assert_eq!(s.count_notes(), 0);
    }

    #[test]
    fn save_load_roundtrip_and_no_tmp_left() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        let rel = s.new_note_path("01J1");
        let n = Note {
            id: "01J1".into(),
            created: "t".into(),
            updated: "t".into(),
            source_url: None,
            source_title: None,
            source_app: None,
            color: None,
            pinned: false,
            secret: false,
            body: "hi".into(),
            ..Default::default()
        };
        s.save(&rel, &n).unwrap();
        assert_eq!(s.load(&rel).unwrap(), n);
        assert!(
            !dir.path()
                .join(&rel)
                .with_extension("md")
                .parent()
                .unwrap()
                .read_dir()
                .unwrap()
                .any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        );
    }

    #[test]
    fn invalid_files_are_skipped_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        std::fs::write(dir.path().join("notes/broken.md"), b"\xff\xfe\x00").unwrap();
        let (loaded, skipped) = s.load_all();
        assert!(loaded.is_empty());
        assert_eq!(skipped.len(), 1);
    }

    #[test]
    fn delete_keeps_attachments_while_duplicate_id_exists() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        let n = Note {
            id: "01J1".into(),
            created: "t".into(),
            updated: "t".into(),
            ..Default::default()
        };
        s.save("notes/01J1.md", &n).unwrap();
        s.save("notes/01J1 (1).md", &n).unwrap(); // 模拟冲突副本
        std::fs::create_dir_all(dir.path().join("attachments/01J1")).unwrap();
        std::fs::write(dir.path().join("attachments/01J1/a.png"), b"x").unwrap();
        s.delete_to_trash("notes/01J1 (1).md").unwrap();
        assert!(dir.path().join("attachments/01J1").exists()); // 仍有同 id 文件，附件不动
        s.delete_to_trash("notes/01J1.md").unwrap();
        assert!(!dir.path().join("attachments/01J1").exists()); // 最后一个才移走
    }

    #[test]
    fn purge_keeps_attachments_while_another_trashed_copy_shares_the_id() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        let n = Note {
            id: "01J1".into(),
            created: "t".into(),
            updated: "t".into(),
            ..Default::default()
        };
        s.save("notes/A.md", &n).unwrap();
        s.save("notes/B.md", &n).unwrap();
        std::fs::create_dir_all(dir.path().join("attachments/01J1")).unwrap();
        std::fs::write(dir.path().join("attachments/01J1/a.png"), b"x").unwrap();

        s.delete_to_trash("notes/A.md").unwrap();
        s.delete_to_trash("notes/B.md").unwrap();

        let has_dir = || {
            std::fs::read_dir(dir.path().join(".trash"))
                .unwrap()
                .flatten()
                .any(|entry| entry.path().is_dir())
        };
        assert!(has_dir());

        // Purging one copy must leave the attachment directory for the other
        // trashed copy, which is still restorable.
        s.purge_entry("A.md").unwrap();
        assert!(has_dir(), "the other trashed copy still owns the images");

        s.purge_entry("B.md").unwrap();
        assert!(!has_dir(), "the last copy takes the images with it");
    }

    #[test]
    fn trashed_attachment_lookup_does_not_match_a_longer_id() {
        // `.trash/` 里同时存在 id "AB" 与 id "AB-1" 的附件目录：前缀匹配会让
        // 清理 "AB" 时误删 "AB-1" 的图片。新命名 "{id}.{timestamp}" 按首个 '.'
        // 精确切分，旧命名 "{id}-{数字时间戳}" 才按 '-' 归属。
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        let trash = dir.path().join(".trash");
        let mk = |name: &str| {
            let path = trash.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let own_new = mk("AB.2026-12-15T10-00-00Z");
        let own_legacy = mk("AB-20261215100000");
        let other = mk("AB-1.2026-12-15T10-00-00Z");
        let unrelated = mk("A.2026-12-15T10-00-00Z");

        let mut found = s.trashed_attachment_dirs("AB");
        found.sort();
        assert_eq!(
            found,
            vec![own_legacy, own_new],
            "只认属于 AB 的目录，不能把 AB-1 的附件当成自己的"
        );
        assert!(!found.contains(&other));
        assert!(!found.contains(&unrelated));
        assert!(s.trashed_attachment_dirs("AB-1").contains(&other));
    }

    #[test]
    fn migrate_copies_notes_and_attachments_without_overwrite() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let s = NoteStore::new(src.path().to_path_buf());
        let n = Note {
            id: "01J1".into(),
            created: "t".into(),
            updated: "t".into(),
            ..Default::default()
        };
        s.save("notes/01J1.md", &n).unwrap();
        std::fs::create_dir_all(src.path().join("attachments/01J1")).unwrap();
        std::fs::write(src.path().join("attachments/01J1/a.png"), b"x").unwrap();
        let copied = s.copy_store_to(dst.path()).unwrap();
        assert_eq!(copied, 2);
        assert!(dst.path().join("notes/01J1.md").exists());
        assert!(dst.path().join("attachments/01J1/a.png").exists());
    }

    #[test]
    fn migrate_copies_vault_config_with_the_notes() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let s = NoteStore::new(src.path().to_path_buf());
        std::fs::write(src.path().join("vault.json"), b"{\"version\":1}").unwrap();
        // Unrelated JSON at the root must not be copied.
        std::fs::write(src.path().join("notes.json"), b"{}").unwrap();

        s.copy_store_to(dst.path()).unwrap();
        assert_eq!(
            std::fs::read(dst.path().join("vault.json")).unwrap(),
            b"{\"version\":1}"
        );
        assert!(!dst.path().join("notes.json").exists());
    }

    #[test]
    fn migrate_copies_ai_key_file() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let s = NoteStore::new(src.path().to_path_buf());
        std::fs::write(src.path().join("ai.json.enc"), b"{\"version\":1}").unwrap();
        s.copy_store_to(dst.path()).unwrap();
        assert!(dst.path().join("ai.json.enc").exists());
    }

    #[test]
    fn migrate_skips_existing_target_files() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let s = NoteStore::new(src.path().to_path_buf());
        let n = Note {
            id: "01J1".into(),
            created: "t".into(),
            updated: "t".into(),
            body: "source".into(),
            ..Default::default()
        };
        s.save("notes/01J1.md", &n).unwrap();
        // The target already holds a same-named file: it must not be overwritten.
        std::fs::create_dir_all(dst.path().join("notes")).unwrap();
        std::fs::write(dst.path().join("notes/01J1.md"), "keep me").unwrap();
        let copied = s.copy_store_to(dst.path()).unwrap();
        assert_eq!(copied, 0);
        assert_eq!(
            std::fs::read_to_string(dst.path().join("notes/01J1.md")).unwrap(),
            "keep me"
        );
    }

    #[test]
    fn restore_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        let n = Note {
            id: "01J1".into(),
            created: "t".into(),
            updated: "t".into(),
            body: "hello".into(),
            ..Default::default()
        };
        s.save("notes/01J1.md", &n).unwrap();
        s.delete_to_trash("notes/01J1.md").unwrap();
        let trash_name = s.list_trash().first().unwrap().trash_name.clone();
        let rel = s.restore(&trash_name).unwrap();
        assert_eq!(rel, "notes/01J1.md");
        assert_eq!(s.load(&rel).unwrap(), n);
    }

    #[test]
    fn store_rejects_traversal_absolute_and_reserved_paths() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        std::fs::write(dir.path().join("vault.json"), b"keep-me").unwrap();
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        std::fs::write(dir.path().join("notes/A.md"), "---\nid: A\n---\n\nhi").unwrap();
        std::fs::create_dir_all(dir.path().join(".trash/subdir")).unwrap();
        std::fs::write(dir.path().join(".trash/subdir/x.txt"), b"x").unwrap();

        let bad_rels = [
            "../vault.json",
            "notes/../vault.json",
            "notes/sub/A.md",
            "notes\\A.md",
            "vault.json",
            "notes/CON.md",
            "notes/A.md.",
            "/etc/passwd",
            "C:\\Windows\\win.ini",
        ];
        for bad in bad_rels {
            assert!(s.load(bad).is_err(), "load must reject {bad}");
            assert!(
                s.save(bad, &Note::default()).is_err(),
                "save must reject {bad}"
            );
            assert!(s.delete_to_trash(bad).is_err(), "delete must reject {bad}");
        }

        let bad_trash = [
            "../vault.json",
            "../notes",
            "subdir",
            "subdir/x.txt",
            "CON",
            "a.md.",
            "/etc/passwd",
            "C:\\Windows",
        ];
        for bad in bad_trash {
            assert!(s.restore(bad).is_err(), "restore must reject {bad}");
            assert!(s.purge_entry(bad).is_err(), "purge_entry must reject {bad}");
        }

        assert!(dir.path().join("vault.json").exists());
        assert!(dir.path().join("notes/A.md").exists());
        assert!(dir.path().join(".trash/subdir/x.txt").exists());
    }

    #[test]
    fn safe_name_boundaries_reject_controls_devices_and_oversized_names() {
        // is_safe_id: 64 bytes is the cap; anything longer is rejected.
        assert!(is_safe_id(&"a".repeat(64)));
        assert!(!is_safe_id(&"a".repeat(65)));

        // is_safe_note_filename inherits the 128-byte single-name cap
        // (including the ".md" suffix).
        let ok_128 = format!("{}.md", "a".repeat(125));
        let too_long = format!("{}.md", "a".repeat(126));
        assert!(is_safe_note_filename(&ok_128));
        assert!(!is_safe_note_filename(&too_long));
        assert!(!is_safe_note_filename(".md"));
        // The shortest valid name is a single-character stem plus ".md".
        assert!(is_safe_note_filename("a.md"));
        for bad in [
            "", ".", "..", "a/b.md", "a\\b.md", "a\nb.md", "a\tb.md", "a\0b.md", "a:b.md", "a.md ",
            "a.md.", "CON.md", "aux.txt", "NUL",
        ] {
            assert!(
                !is_safe_note_filename(bad),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn resolve_rejects_long_and_control_note_trash_and_attachment_names() {
        let dir = tempfile::tempdir().unwrap();
        let s = NoteStore::new(dir.path().to_path_buf());
        let long_note = format!("notes/{}.md", "a".repeat(126));
        assert!(s.load(&long_note).is_err());
        assert!(s.load("notes/").is_err());
        assert!(s.load("notes/a.md\0").is_err());
        assert!(s.load("notes/a.md\n").is_err());
        assert!(s.purge_entry("a\tb").is_err());
        assert!(s.purge_entry(&"b".repeat(129)).is_err());
        assert!(s.restore(&"b".repeat(129)).is_err());

        let name_128 = format!("{}.png", "a".repeat(124));
        let name_129 = format!("{}.png", "a".repeat(125));
        assert!(s.attachment_file("01J1", &name_128).is_some());
        assert!(s.attachment_file("01J1", &name_129).is_none());
        for bad in [
            "",
            ".",
            "..",
            "img.png.",
            "img.png ",
            "img.png\t",
            "CON.png",
            "C:evil.png",
            "a\\b.png",
            "a/b.png",
        ] {
            assert!(
                s.attachment_file("01J1", bad).is_none(),
                "expected {bad:?} to be rejected"
            );
        }
    }
}
