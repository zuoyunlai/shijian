//! System session events that must lock the vault immediately: workstation
//! lock, console disconnect, and system suspend.
//!
//! - Windows: hidden top-level window receiving `WM_WTSSESSION_CHANGE` and
//!   `WM_POWERBROADCAST`.
//! - macOS: `NSWorkspaceWillSleepNotification` and the distributed
//!   `com.apple.screenIsLocked` notification.
//! - Linux: systemd-logind `Session.Lock` and `Manager.PrepareForSleep(true)`
//!   D-Bus signals.
//!
//! The idle timer still locks the vault after the configured inactivity period
//! even on desktops that do not emit one of these events.

use std::sync::OnceLock;

use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// Starts the platform session listener. Failures are logged, not fatal.
pub fn start(app: &AppHandle) {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    let _ = APP_HANDLE.set(app.clone());
    #[cfg(windows)]
    platform::start();
    #[cfg(target_os = "macos")]
    platform::start();
    #[cfg(target_os = "linux")]
    platform::start();
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let _ = app;
}

fn lock_now() {
    let Some(app) = APP_HANDLE.get() else {
        return;
    };
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let locked = {
        let mut core = crate::lock(&state.core);
        if core.vault.is_unlocked() {
            core.lock();
            true
        } else {
            false
        }
    };
    if locked {
        crate::lock(&state.ai_session).clear();
        // The work window holds the same decrypted body; a locked screen must
        // not leave it readable behind the lock screen.
        crate::work::close(app);
        let _ = app.emit("vault-locked", ());
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    use std::mem::size_of;

    use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Power::RegisterSuspendResumeNotification;
    use windows::Win32::System::RemoteDesktop::{
        NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DispatchMessageW,
        GetMessageW, MSG, PBT_APMSUSPEND, RegisterClassExW, TranslateMessage, WINDOW_EX_STYLE,
        WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_OVERLAPPED,
        WTS_CONSOLE_DISCONNECT, WTS_SESSION_LOCK,
    };
    use windows::core::w;

    pub fn start() {
        let _ = std::thread::Builder::new()
            .name("session-lock".into())
            // SAFETY: the thread creates a private message-only window and
            // its wndproc exists for the lifetime of the process.
            .spawn(|| unsafe {
                if let Err(err) = run_loop() {
                    eprintln!("注册系统锁屏监听失败：{err}");
                }
            });
    }

    // SAFETY: runs on a dedicated thread; registers a window class whose
    // wndproc is a valid `extern "system"` function for the process lifetime.
    unsafe fn run_loop() -> Result<(), String> {
        // SAFETY: Win32 window/message APIs are called with valid handles and
        // out-parameters owned by this stack frame.
        unsafe {
            let module = GetModuleHandleW(None).map_err(|err| err.to_string())?;
            let instance = HINSTANCE(module.0);
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                lpszClassName: w!("ShijianSessionWindow"),
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err("RegisterClassExW failed".into());
            }
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("ShijianSessionWindow"),
                w!("ShijianSession"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
            .map_err(|err| err.to_string())?;
            WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION)
                .map_err(|err| err.to_string())?;
            // Suspend notifications arrive as WM_POWERBROADCAST on this window.
            let _power =
                RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE)
                    .map_err(|err| err.to_string())?;
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Ok(())
    }

    // SAFETY: called by Windows on the window's thread; handles are only
    // passed back to Win32 and `lock_now` has no pointer arguments.
    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_WTSSESSION_CHANGE
                if matches!(wparam.0 as u32, WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT) =>
            {
                lock_now();
            }
            WM_POWERBROADCAST if wparam.0 as u32 == PBT_APMSUSPEND => {
                lock_now();
            }
            _ => {}
        }
        // SAFETY: forwards the exact message parameters we received to the
        // system default window procedure.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::lock_now;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AllocAnyThread, define_class, msg_send, sel};
    use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
    use objc2_foundation::{
        NSDistributedNotificationCenter, NSNotification, NSNotificationSuspensionBehavior,
        NSObject, NSObjectProtocol, NSString,
    };

    define_class!(
        // SAFETY: NSObject is the required superclass for an objc2 class.
        #[unsafe(super(NSObject))]
        #[name = "ShijianLockObserver"]
        struct LockObserver;

        impl LockObserver {
            // SAFETY: the selector signature `(handleLock:)` matches
            // `addObserver_selector_name_object` below.
            #[unsafe(method(handleLock:))]
            fn handle_lock(&self, _notification: &NSNotification) {
                lock_now();
            }
        }

        // SAFETY: LockObserver subclasses NSObject and implements no custom
        // memory management, so NSObjectProtocol's requirements are met.
        unsafe impl NSObjectProtocol for LockObserver {}
    );

    pub fn start() {
        // Registration happens during Tauri setup on the main thread; AppKit
        // notification centers deliver selector callbacks on its run loop.
        // SAFETY: registers a zero-ivar observer with selectors that exist on
        // the class; the notification center retains it for the app's lifetime.
        unsafe {
            let this = LockObserver::alloc().set_ivars(());
            let observer: Retained<LockObserver> = msg_send![super(this), init];
            let observer: Retained<AnyObject> = observer.into();
            let observer_ref: &AnyObject = &observer;

            let workspace_center = NSWorkspace::sharedWorkspace().notificationCenter();
            workspace_center.addObserver_selector_name_object(
                observer_ref,
                sel!(handleLock:),
                Some(NSWorkspaceWillSleepNotification),
                None,
            );

            let lock_name = NSString::from_str("com.apple.screenIsLocked");
            let lock_name_ref: &NSString = &lock_name;
            NSDistributedNotificationCenter::defaultCenter()
                .addObserver_selector_name_object_suspensionBehavior(
                    observer_ref,
                    sel!(handleLock:),
                    Some(lock_name_ref),
                    None,
                    NSNotificationSuspensionBehavior::DeliverImmediately,
                );

            // Notification centers do not retain selector observers; keep this
            // observer alive for the process lifetime.
            std::mem::forget(observer);
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::lock_now;

    use std::time::Duration;

    use zbus::MatchRule;
    use zbus::blocking::{Connection, MessageIterator};
    use zbus::message::Type;
    use zbus::zvariant::OwnedObjectPath;

    pub fn start() {
        spawn_listener("session-sleep", watch_sleep);
        spawn_listener("session-lock", watch_lock);
    }

    fn spawn_listener(name: &'static str, listen: fn() -> Result<(), String>) {
        let _ = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                while let Err(err) = listen() {
                    eprintln!("注册系统会话监听失败（{name}）：{err}");
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
    }

    /// `Manager.PrepareForSleep(true)` fires just before the system suspends.
    fn watch_sleep() -> Result<(), String> {
        let conn = Connection::system().map_err(|err| err.to_string())?;
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("org.freedesktop.login1.Manager")
            .map_err(|err| err.to_string())?
            .member("PrepareForSleep")
            .map_err(|err| err.to_string())?
            .path("/org/freedesktop/login1")
            .map_err(|err| err.to_string())?
            .build();
        let messages = MessageIterator::for_match_rule(rule, &conn, Some(16))
            .map_err(|err| err.to_string())?;
        for message in messages {
            let message = message.map_err(|err| err.to_string())?;
            let sleeping: bool = message.body().deserialize().unwrap_or(false);
            if sleeping {
                lock_now();
            }
        }
        Err("logind PrepareForSleep 监听已结束".into())
    }

    /// `Session.Lock` fires when the current session's screen locks.
    fn watch_lock() -> Result<(), String> {
        let conn = Connection::system().map_err(|err| err.to_string())?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "GetSessionByPID",
                &std::process::id(),
            )
            .map_err(|err| err.to_string())?;
        let session_path: OwnedObjectPath =
            reply.body().deserialize().map_err(|err| err.to_string())?;
        let session_path = session_path.to_string();
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("org.freedesktop.login1.Session")
            .map_err(|err| err.to_string())?
            .member("Lock")
            .map_err(|err| err.to_string())?
            .path(session_path.as_str())
            .map_err(|err| err.to_string())?
            .build();
        let messages = MessageIterator::for_match_rule(rule, &conn, Some(16))
            .map_err(|err| err.to_string())?;
        for message in messages {
            let _ = message.map_err(|err| err.to_string())?;
            lock_now();
        }
        Err("logind Session.Lock 监听已结束".into())
    }
}
