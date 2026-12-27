//! Foreground-window tracker.
//!
//! The capture context, the enable gate and the freshness rules are portable.
//! The actual tracking is platform-specific: on Windows a background thread
//! installs a WinEvent hook for `EVENT_SYSTEM_FOREGROUND`; other platforms
//! currently record nothing and therefore report no source (the note still
//! saves, just without the captured app/title).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The captured source is only trusted for this long after the window gained
/// focus; a stale context means "we cannot tell where this came from".
const MAX_AGE: Duration = Duration::from_secs(300);

/// Where the user was when a note was created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureContext {
    pub title: String,
    pub app: String,
    pub at: Instant,
}

/// The most recent foreground window that was not ours.
static CONTEXT: Mutex<Option<CaptureContext>> = Mutex::new(None);

/// Mirrors the persisted `capture_source` setting. While off, the hook callback
/// records nothing, so no source is kept while the feature is disabled.
static ENABLED: AtomicBool = AtomicBool::new(true);

/// Update the capture gate from the `capture_source` setting.
pub fn set_capture_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Whether source capture is currently enabled.
///
/// Only the Windows hook consults it; other platforms record nothing anyway.
#[cfg(any(windows, test))]
pub fn capture_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Whether an age is within the capture window (≤ 300 s).
pub fn is_fresh(age: Duration) -> bool {
    age <= MAX_AGE
}

/// Whether `exe` is this application's own process. Matches the crate name
/// (with or without `.exe`) and, for binaries renamed in dev builds, the
/// running file.
#[cfg(any(windows, test))]
pub fn should_ignore(exe: &str) -> bool {
    let package = env!("CARGO_PKG_NAME");
    if exe.eq_ignore_ascii_case(package) || exe.eq_ignore_ascii_case(&format!("{package}.exe")) {
        return true;
    }
    own_exe_name().is_some_and(|name| exe.eq_ignore_ascii_case(name))
}

/// This process's executable name, resolved once.
///
/// `should_ignore` runs on every foreground switch; `current_exe()` per event
/// was a syscall on the UI's critical path for a value that never changes.
#[cfg(any(windows, test))]
fn own_exe_name() -> Option<&'static str> {
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::env::current_exe().ok().and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
    })
    .as_deref()
}

/// The last foreground context, if it is both fresh and no older than
/// `max_age`.
pub fn recent_context(max_age: Duration) -> Option<CaptureContext> {
    let guard = CONTEXT.lock().ok()?;
    guard.as_ref().and_then(|context| {
        let age = context.at.elapsed();
        (is_fresh(age) && age <= max_age).then(|| context.clone())
    })
}

#[cfg(windows)]
mod platform {
    use super::*;

    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetMessageW, GetWindowTextW,
        GetWindowThreadProcessId, MSG, PostThreadMessageW, TranslateMessage, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_QUIT,
    };
    use windows::core::PWSTR;

    const TITLE_LEN: usize = 512;
    const PATH_LEN: usize = 1024;

    /// The tracker thread id, 0 until the thread starts.
    static TRACKER_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Starts the tracker thread. It runs until [stop_tracker] posts
    /// `WM_QUIT`, which makes `GetMessageW` return 0 so the hook is unhooked
    /// instead of dying with the process.
    pub fn start_tracker() {
        // SAFETY: the spawned thread owns the Win32 message loop and hook;
        // the hook is unhooked before the thread exits, so no callback outlives it.
        std::thread::spawn(|| unsafe {
            TRACKER_THREAD.store(GetCurrentThreadId(), std::sync::atomic::Ordering::SeqCst);
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if hook.is_invalid() {
                eprintln!("注册前台窗口钩子失败");
                return;
            }

            let mut message = MSG::default();
            // GetMessageW returns >0 for a message, 0 for WM_QUIT, -1 on error.
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }

            let _ = UnhookWinEvent(hook);
        });
    }

    // SAFETY: invoked by the Win32 hook with a window handle owned by the
    // system; the callback only reads window metadata and never retains it.
    unsafe extern "system" fn on_foreground(
        _hook: HWINEVENTHOOK,
        _event: u32,
        window: HWND,
        _object_id: i32,
        _child_id: i32,
        _thread_id: u32,
        _time: u32,
    ) {
        if window.0.is_null() {
            return;
        }
        if !capture_enabled() {
            return;
        }

        // SAFETY: `window` was checked non-null above and is only read during
        // this callback while the system still owns it.
        let title = unsafe { window_title(window) };
        let app = unsafe { window_app(window) };
        if should_ignore(&app) {
            return;
        }

        let context = CaptureContext {
            title,
            app,
            at: Instant::now(),
        };
        if let Ok(mut guard) = CONTEXT.lock() {
            *guard = Some(context);
        }
    }

    // SAFETY: `window` must be a valid HWND; the caller checked it is non-null.
    unsafe fn window_title(window: HWND) -> String {
        let mut buffer = [0u16; TITLE_LEN];
        // SAFETY: `buffer` is a writable stack array; Win32 writes at most its length.
        let len = unsafe { GetWindowTextW(window, &mut buffer) }.max(0) as usize;
        String::from_utf16_lossy(&buffer[..len]).trim().to_owned()
    }

    // SAFETY: `window` must be a valid HWND; the caller checked it is non-null.
    unsafe fn window_app(window: HWND) -> String {
        let mut pid = 0u32;
        // SAFETY: `window` is valid and `pid` is a unique writable out-param.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid as *mut u32)) };
        if pid == 0 {
            return String::new();
        }

        // SAFETY: `pid` came from the window above; OpenProcess only reads it
        // and returns a handle we close below (or null on failure).
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return String::new();
        };
        // SAFETY: `process` is the live handle just returned by OpenProcess.
        let app = unsafe { process_name(process) };
        // SAFETY: `process` is a valid handle owned by this function.
        let _ = unsafe { CloseHandle(process) };
        app
    }

    // SAFETY: `process` must be a live process handle with query rights.
    unsafe fn process_name(process: HANDLE) -> String {
        let mut buffer = [0u16; PATH_LEN];
        let mut size = buffer.len() as u32;
        // SAFETY: `buffer` is mounted with `size` = its length; Win32 writes at
        // most `size` UTF-16 units into it.
        if unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut size,
            )
        }
        .is_err()
        {
            return String::new();
        }

        let path = String::from_utf16_lossy(&buffer[..size as usize]);
        path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned()
    }

    /// Posts `WM_QUIT` to the tracker thread, ending its message loop.
    pub fn stop_tracker() {
        let thread = TRACKER_THREAD.load(Ordering::SeqCst);
        if thread == 0 {
            return;
        }
        // The loop is blocked in GetMessageW; WM_QUIT makes it return 0.
        // SAFETY: `thread` is the live tracker thread id recorded at startup;
        // posting WM_QUIT only ends its message loop.
        unsafe {
            let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(windows)]
pub use platform::{start_tracker, stop_tracker};

/// Source capture is Windows-only for now; other platforms keep notes
/// working without an attributed source.
#[cfg(not(windows))]
pub fn start_tracker() {}

/// Asks the tracker thread to exit its message loop. A no-op elsewhere.
#[cfg(not(windows))]
pub fn stop_tracker() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freshness_and_self_ignore() {
        assert!(is_fresh(std::time::Duration::from_secs(299)));
        assert!(!is_fresh(std::time::Duration::from_secs(301)));
        assert!(should_ignore("shijian.exe"));
        assert!(should_ignore("shijian"));
        assert!(!should_ignore("chrome.exe"));
    }

    #[test]
    fn freshness_boundary_is_inclusive_at_max_age() {
        assert!(is_fresh(Duration::ZERO));
        assert!(is_fresh(Duration::from_secs(300)));
        assert!(!is_fresh(Duration::from_millis(300_001)));
        // Case-insensitive, and a longer executable name that merely starts
        // with the crate name is a different app.
        assert!(should_ignore("SHIJIAN.EXE"));
        assert!(!should_ignore("shijian-helper.exe"));
    }

    #[test]
    fn capture_gate_toggles() {
        set_capture_enabled(false);
        assert!(!capture_enabled());
        set_capture_enabled(true);
        assert!(capture_enabled());
    }
}
