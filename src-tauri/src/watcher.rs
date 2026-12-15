// Watches the data directories for external changes and reports a debounced
// "something changed" signal. The full index rebuild happens in the caller.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecursiveMode, Watcher};

/// How long the watcher waits for quiet before reporting a change batch.
const DEBOUNCE: Duration = Duration::from_millis(300);

/// How often the background thread wakes up to notice a stop request.
const POLL: Duration = Duration::from_millis(250);

/// Upper bound on one coalescing window. A busy sync keeps resetting the quiet
/// timer, and without a ceiling the batch would never be reported — the UI
/// would simply stop updating while thousands of files land.
const MAX_DEBOUNCE: Duration = Duration::from_millis(2_000);

/// Handle to a running watcher. Dropping it does not stop the thread; call
/// [`WatcherHandle::stop`] when the watched root is about to be replaced.
pub struct WatcherHandle {
    stop: Arc<AtomicBool>,
}

impl WatcherHandle {
    /// Asks the background thread to exit. It wakes up within [`POLL`].
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for WatcherHandle {
    /// Dropping the handle stops the thread. Relying on the caller to remember
    /// `stop` leaked a thread and a watch registration on every data-directory
    /// switch that forgot.
    fn drop(&mut self) {
        self.stop();
    }
}

/// Watches `<root>/notes`, `<root>/attachments` and `<root>/inbox` recursively
/// and calls `on_change` with the affected paths once after a burst of relevant
/// events goes quiet for [`DEBOUNCE`]. Paths for which `should_ignore` returns
/// true are filtered out; when nothing remains the callback is not invoked. The
/// watcher keeps itself alive on a background thread until [`WatcherHandle::stop`].
///
/// Events for paths whose file name ends in `.tmp` are ignored: note writes are
/// atomic (temp file + rename), so the rename already reports the real file and
/// reaction to the half-written temporary would be wasteful.
pub fn start_watcher(
    root: PathBuf,
    should_ignore: impl Fn(&Path) -> bool + Send + 'static,
    on_change: impl Fn(Vec<PathBuf>) + Send + 'static,
) -> WatcherHandle {
    let dirs = [
        root.join("notes"),
        root.join("attachments"),
        root.join("inbox"),
    ];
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
            return WatcherHandle {
                stop: Arc::new(AtomicBool::new(true)),
            };
        }
    };
    for dir in &dirs {
        if let Err(err) = watcher.watch(dir, RecursiveMode::Recursive) {
            eprintln!("监听目录 {} 失败：{err}", dir.display());
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    std::thread::spawn(move || {
        // Keeping the watcher in scope keeps the background watch alive; when
        // this thread ends, dropping it stops the events.
        let _watcher = watcher;

        loop {
            if stop_thread.load(Ordering::Relaxed) {
                return;
            }
            // Block until a change we care about arrives (or a stop request
            // turns the next timeout into an exit).
            let event = match event_rx.recv_timeout(POLL) {
                Ok(Ok(event)) => event,
                Ok(Err(err)) => {
                    eprintln!("文件监听错误：{err}");
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            if !is_relevant(&event) {
                continue;
            }

            // Coalesce the burst: wait until no relevant event has arrived for
            // `DEBOUNCE`, collecting every relevant path once.
            let mut changed: Vec<PathBuf> = Vec::new();
            collect_paths(&event, &mut changed);
            let started = Instant::now();
            let mut deadline = started + DEBOUNCE;
            loop {
                if stop_thread.load(Ordering::Relaxed) {
                    return;
                }
                let now = Instant::now();
                if now >= deadline || now.duration_since(started) >= MAX_DEBOUNCE {
                    break;
                }
                match event_rx.recv_timeout((deadline - now).min(POLL)) {
                    Ok(Ok(event)) => {
                        if is_relevant(&event) {
                            collect_paths(&event, &mut changed);
                            deadline = Instant::now() + DEBOUNCE;
                        }
                    }
                    Ok(Err(err)) => eprintln!("文件监听错误：{err}"),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }

            // An atomic overwrite on Windows reports the target twice (removed
            // and modified), so collapse repeated paths before handing them on.
            changed.sort();
            changed.dedup();
            let changed: Vec<PathBuf> = changed
                .into_iter()
                .filter(|path| !should_ignore(path))
                .collect();
            if !changed.is_empty() {
                on_change(changed);
            }
        }
    });

    WatcherHandle { stop }
}

/// Adds an event's non-temporary paths to `paths`.
fn collect_paths(event: &Event, paths: &mut Vec<PathBuf>) {
    paths.extend(event.paths.iter().filter(|path| !is_tmp(path)).cloned());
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
    fn debounces_ignores_tmp_and_reports_paths() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _handle = start_watcher(
            d.path().to_path_buf(),
            |_| false,
            move |paths| {
                let _ = tx.send(paths);
            },
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::write(d.path().join("notes/a.md"), "x").unwrap();
        std::fs::write(d.path().join("notes/b.md.tmp"), "x").unwrap();

        // macOS may deliver an early batch or report the watched directory
        // rather than the file path; wait for the trigger, but the atomic-write
        // temp file must never surface.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut fired = false;
        while std::time::Instant::now() < deadline {
            match rx.recv_timeout(std::time::Duration::from_millis(250)) {
                Ok(paths) => {
                    assert!(
                        !paths.iter().any(|path| path.ends_with("b.md.tmp")),
                        "temp files must be ignored: {paths:?}"
                    );
                    fired = true;
                    break;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(fired, "real file should trigger");
        // Debounced: no second batch shortly after.
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(600))
                .is_err()
        );
    }

    #[test]
    fn paths_the_caller_ignores_do_not_trigger() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("notes")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _handle = start_watcher(
            d.path().to_path_buf(),
            |_| true,
            move |_paths| {
                let _ = tx.send(());
            },
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::write(d.path().join("notes/ignored.md"), "x").unwrap();
        assert!(rx.recv_timeout(std::time::Duration::from_secs(1)).is_err());
    }
}
