//! Filesystem helpers shared by every writer: durable atomic writes and
//! Windows-tolerant renames.
//!
//! Every persisted file in this app (notes, settings, the AI key file, the
//! vault configuration) must never be observed half-written: a sync client, an
//! indexer or a crash can observe the bytes between the write and the rename.
//! The pattern is always "write a sibling temp file, flush it to disk, rename
//! it over the target".

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Number of rename attempts before giving up.
const RENAME_ATTEMPTS: u32 = 6;

/// 进程内原子计数器，保证同进程并发写入各自拿到不同的临时文件名；跨进程再靠 pid 区分。
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A sibling temp path next to `path`, so the rename stays on one volume.
///
/// 文件名带 `pid` 与原子计数器后缀：`settings.json` 固定用 `.tmp` 时，
/// `init_data_dir` 与主线程 `save_settings` 并发会 `File::create`/重命名同一个
/// 临时文件，互相写坏。每次调用生成唯一名，避免并发写入冲突。
pub fn sibling_tmp(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    let pid = std::process::id();
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    name.push(format!(".tmp.{pid}.{n}"));
    path.with_file_name(name)
}

/// True when the error is a transient Windows sharing violation: a sync
/// client (OneDrive, 坚果云) or an antivirus scanner briefly holds the file
/// open, and the very next attempt succeeds.
fn is_transient(err: &io::Error) -> bool {
    if cfg!(windows) {
        // ERROR_SHARING_VIOLATION (32) and ERROR_ACCESS_DENIED (5).
        matches!(err.raw_os_error(), Some(32) | Some(5))
    } else {
        false
    }
}

/// True for Windows `ERROR_NOT_SAME_DEVICE` (17): `MoveFileEx` refuses to
/// replace a file that the filesystem treats as living on another volume —
/// which is also what happens to an AppData file redirected into an MSIX
/// package's virtual store (the "same directory" temp file is not considered
/// the same volume as the redirected target).
fn is_cross_device(err: &io::Error) -> bool {
    cfg!(windows) && err.raw_os_error() == Some(17)
}

/// Cross-device fallback for a file rename: copy over the target in place
/// (which keeps the target's existing attributes, encryption and hard links)
/// and then remove the source.
fn copy_replace(from: &Path, to: &Path) -> io::Result<()> {
    if !std::fs::metadata(from)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cross-device move only supports files",
        ));
    }
    std::fs::copy(from, to)?;
    // Opened for writing: FlushFileBuffers needs write access.
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(to) {
        file.sync_all()?;
    }
    std::fs::remove_file(from)?;
    sync_parent(to);
    Ok(())
}

/// Renames `from` onto `to`, retrying briefly while Windows reports that a
/// sync client or scanner still holds the target open.
pub fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut last: Option<io::Error> = None;
    for attempt in 0..RENAME_ATTEMPTS {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if is_cross_device(&err) {
                    return copy_replace(from, to);
                }
                if !is_transient(&err) {
                    return Err(err);
                }
                last = Some(err);
                // 10ms, 20ms, 40ms… up to ~320ms in total.
                std::thread::sleep(std::time::Duration::from_millis(10 << attempt.min(5)));
            }
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("rename failed")))
}

/// Writes `bytes` to `path` atomically and durably.
///
/// The temp file is flushed with `sync_all` before the rename, so a crash
/// right after the rename leaves the target complete rather than truncated.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = sibling_tmp(path);
    let result = (|| -> io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        rename_with_retry(&tmp, path)?;
        sync_parent(path);
        Ok(())
    })();
    if result.is_err() {
        // Never leave a half-written temp file behind.
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Copies `from` to `to` atomically: the copy lands on a sibling temp file
/// first, so a crash mid-copy can never leave a truncated file at `to`.
pub fn atomic_copy(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = sibling_tmp(to);
    let result = (|| -> io::Result<()> {
        std::fs::copy(from, &tmp)?;
        // Opened for writing: `FlushFileBuffers` (what `sync_all` calls on
        // Windows) needs write access, and a read-only handle fails with
        // "Access denied".
        let file = std::fs::OpenOptions::new().write(true).open(&tmp)?;
        file.sync_all()?;
        drop(file);
        rename_with_retry(&tmp, to)?;
        sync_parent(to);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Best-effort directory fsync so a crash right after rename cannot lose the
/// directory entry on Unix. Windows does not open directories for fsync.
#[cfg(unix)]
fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent()
        && let Ok(dir) = std::fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_the_target_and_leaves_no_temp() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a.txt");
        atomic_write(&target, b"one").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "one");
        atomic_write(&target, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "two");
        assert!(!dir.path().join("a.txt.tmp").exists());
    }

    #[test]
    fn atomic_copy_never_leaves_a_partial_target() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from.txt");
        std::fs::write(&from, b"payload").unwrap();
        let to = dir.path().join("sub/to.txt");
        atomic_copy(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "payload");
        assert!(!to.with_file_name("to.txt.tmp").exists());
    }
}
