// Watches the data directories for external changes and reports a debounced
// "something changed" signal. The full index rebuild happens in the caller.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecursiveMode, Watcher};

/// How long the watcher waits for quiet before reporting a change batch.
const DEBOUNCE: Duration = Duration::from_millis(300);

/// Watches `<root>/notes` and `<root>/attachments` recursively and calls
/// `on_change` once after a burst of relevant events goes quiet for
/// [`DEBOUNCE`]. The watcher keeps itself alive on a background thread for the
/// rest of the process; the caller does not need to hold a handle.
///
/// Events for paths whose file name ends in `.tmp` are ignored: note writes are
/// atomic (temp file + rename), so the rename already reports the real file and
/// reaction to the half-written temporary would be wasteful.
pub fn start_watcher(root: PathBuf, on_change: impl Fn() + Send + 'static) {
    let dirs = [root.join("notes"), root.join("attachments")];
    for dir in &dirs {
        if let Err(err) = std::fs::create_dir_all(dir) {
            eprintln!("创建监听目录 {} 失败：{err}", dir.display());
        }
    }

    let (event_tx, event_rx) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher = match notify::recommended_watcher(move |res| {
        let _ = event_tx.send(res);
    }) {
        Ok(watcher) => watcher,
        Err(err) => {
            eprintln!("创建文件监听失败：{err}");
            return;
        }
    };
    for dir in &dirs {
        if let Err(err) = watcher.watch(dir, RecursiveMode::Recursive) {
            eprintln!("监听目录 {} 失败：{err}", dir.display());
        }
    }

    std::thread::spawn(move || {
        // Keeping the watcher in scope keeps the background watch alive; when
        // this thread ends, dropping it stops the events.
        let _watcher = watcher;

        loop {
            // Block until a change we care about arrives.
            match event_rx.recv() {
                Ok(Ok(event)) => {
                    if !is_relevant(&event) {
                        continue;
                    }
                }
                Ok(Err(err)) => {
                    eprintln!("文件监听错误：{err}");
                    continue;
                }
                Err(_) => return,
            }

            // Coalesce the burst: wait until no relevant event has arrived for
            // `DEBOUNCE` before reporting the batch once.
            let mut deadline = Instant::now() + DEBOUNCE;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match event_rx.recv_timeout(deadline - now) {
                    Ok(Ok(event)) => {
                        if is_relevant(&event) {
                            deadline = Instant::now() + DEBOUNCE;
                        }
                    }
                    Ok(Err(err)) => eprintln!("文件监听错误：{err}"),
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            on_change();
        }
    });
}

/// Whether an event should extend the debounce window and trigger a refresh.
/// Read-only access events are ignored (they cannot change note content) as are
/// events that only touch our atomic-write `.tmp` files.
fn is_relevant(event: &Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.iter().any(|path| !is_tmp(path))
}

fn is_tmp(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with(".tmp"))
}

#[cfg(test)]
mod tests {
    use super::start_watcher;

    #[test]
    fn debounces_and_ignores_tmp() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        start_watcher(d.path().to_path_buf(), move || {
            let _ = tx.send(());
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::write(d.path().join("notes/a.md"), "x").unwrap();
        std::fs::write(d.path().join("notes/b.md.tmp"), "x").unwrap();
        let hit = rx.recv_timeout(std::time::Duration::from_secs(2));
        assert!(hit.is_ok()); // 真实文件触发
        assert!(rx.recv_timeout(std::time::Duration::from_millis(600)).is_err()); // 无第二批（去抖 + tmp 忽略）
    }
}
