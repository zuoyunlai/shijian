//! System session events that must lock the vault immediately: workstation
//! lock, console disconnect, and system suspend.
//!
//! Windows listens on a hidden top-level window for `WM_WTSSESSION_CHANGE` and
//! `WM_POWERBROADCAST`. Other platforms have no listener here; the idle timer
//! still locks the vault after the configured inactivity period (and elapsed
//! wall time covers a sleep on platforms that report it).

use tauri::AppHandle;
#[cfg(windows)]
use tauri::{Emitter, Manager};

#[cfg(windows)]
use crate::AppState;

#[cfg(windows)]
static APP_HANDLE: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

/// Starts the platform session listener. Failures are logged, not fatal.
pub fn start(app: &AppHandle) {
    #[cfg(windows)]
    platform::start(app);
    #[cfg(not(windows))]
    let _ = app;
}

#[cfg(windows)]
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

    pub fn start(app: &AppHandle) {
        let _ = super::APP_HANDLE.set(app.clone());
        let _ = std::thread::Builder::new()
            .name("session-lock".into())
            .spawn(|| unsafe {
                if let Err(err) = run_loop() {
                    eprintln!("注册系统锁屏监听失败：{err}");
                }
            });
    }

    unsafe fn run_loop() -> Result<(), String> {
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
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}
