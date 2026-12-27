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

mod names;
pub use names::is_safe_id;
pub(crate) use names::{is_safe_attachment_name, is_safe_note_filename, is_safe_single_name};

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

mod copy;
mod files;
mod history;
mod maintenance;
mod trash;

#[cfg(test)]
mod tests;
