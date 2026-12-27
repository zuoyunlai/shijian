//! 剪藏热键的“选中即剪藏”：把前台窗口里选中的内容复制到剪贴板，再让面板读取。
//!
//! Windows 上通过 `SendInput` 模拟一次 Ctrl+C，把浏览器（或其它应用）的选区
//! 连同 HTML 片段与来源链接一起放进剪贴板；没有选区时剪贴板不变，面板仍按
//! 原有逻辑剪藏剪贴板内容。其他平台不模拟按键，维持原行为。

use std::sync::atomic::{AtomicBool, Ordering};

/// 一次模拟复制正在进行。模拟按键可能再次命中同一个热键回调（例如用户还
/// 按着修饰键），这时必须忽略，否则会反复触发。
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 尝试进入一次模拟复制；已在进行时返回 `false`。
pub fn begin() -> bool {
    IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

/// 放开闸门。调用方应稍等片刻再调用，让模拟按键引发的热键回调先被忽略。
pub fn end() {
    IN_FLIGHT.store(false, Ordering::SeqCst);
}

/// 把当前前台窗口的选区复制到剪贴板。失败或没有选区时静默返回，剪贴板
/// 保持原样，调用方照常滑出面板。
#[cfg(windows)]
pub fn copy_foreground_selection() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    /// 修饰键松开最多等这么久：用户可能仍按着热键组合。
    const MODIFIER_WAIT: Duration = Duration::from_millis(600);
    /// 复制后等剪贴板序号变化的时间；Chromium 通常十几毫秒内完成。
    const CLIPBOARD_WAIT: Duration = Duration::from_millis(450);

    // SAFETY: GetForegroundWindow takes no arguments and returns a handle
    // that is only compared/queried, never dereferenced.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return;
    }
    let mut pid = 0u32;
    // SAFETY: `hwnd` was checked non-null; `pid` is a unique writable out-param.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    // 前台是自己（面板内）就不模拟：否则会把复制发到自己的编辑器里。
    // SAFETY: GetCurrentProcessId takes no arguments and cannot fail.
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return;
    }
    if is_console_window(hwnd) {
        // 终端里没有选区时模拟 Ctrl+C 会中断正在运行的程序。
        return;
    }

    // Wait for the hotkey's modifiers to be released. If they are still held
    // after the timeout, abort instead of injecting a Ctrl+C that could be
    // combined with Alt/Shift/Win into a different, destructive shortcut.
    if !wait_modifiers_released(MODIFIER_WAIT) {
        return;
    }
    // Re-check the foreground window right before sending: the user may have
    // switched apps (Alt-Tab) while we waited for the modifiers. Sending Ctrl+C
    // to the wrong window could interrupt a terminal or trigger an unrelated
    // shortcut in whatever app now has focus.
    // SAFETY: takes no arguments; the returned handle is only compared.
    let current = unsafe { GetForegroundWindow() };
    if current.0 != hwnd.0 {
        return;
    }
    let mut current_pid = 0u32;
    // SAFETY: `current` is the handle just returned; `current_pid` is writable.
    unsafe { GetWindowThreadProcessId(current, Some(&mut current_pid)) };
    // SAFETY: GetCurrentProcessId takes no arguments and cannot fail.
    if current_pid != pid || current_pid == 0 || current_pid == unsafe { GetCurrentProcessId() } {
        return;
    }
    if is_console_window(current) {
        return;
    }
    // SAFETY: takes no arguments and returns the current sequence number.
    let before = unsafe { GetClipboardSequenceNumber() };
    if !send_ctrl_c() {
        return;
    }
    let deadline = Instant::now() + CLIPBOARD_WAIT;
    while Instant::now() < deadline {
        // SAFETY: takes no arguments and returns the current sequence number.
        if unsafe { GetClipboardSequenceNumber() } != before {
            break;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}

/// 非 Windows 平台无法可靠地向前台应用注入按键，维持读取剪贴板的原行为。
#[cfg(not(windows))]
pub fn copy_foreground_selection() {}

/// 控制台 / 终端窗口：没有选区时 Ctrl+C 是“中断”，不是“复制”。
#[cfg(windows)]
fn is_console_window(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;

    let mut buf = [0u16; 64];
    // SAFETY: `buf` is a writable stack array and Win32 writes at most its length.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return false;
    }
    let class = String::from_utf16_lossy(&buf[..len as usize]);
    [
        "ConsoleWindowClass",
        "CASCADIA_HOSTING_WINDOW_CLASS",
        "mintty",
        "Alacritty",
        "org.wezfurlong.wezterm",
    ]
    .iter()
    .any(|name| class.eq_ignore_ascii_case(name))
}

/// 等热键的修饰键松开，避免合成的 Ctrl+C 被仍按着的 Alt 变成热键本身。
#[cfg(windows)]
fn wait_modifiers_released(timeout: std::time::Duration) -> bool {
    use std::time::Instant;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    // Ctrl、Alt、Shift、左右 Win。
    const MODIFIER_VKS: [i32; 5] = [0x11, 0x12, 0x10, 0x5B, 0x5C];
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let held = MODIFIER_VKS
            .iter()
            // SAFETY: GetAsyncKeyState only reads keyboard state for a virtual-key code.
            .any(|vk| (unsafe { GetAsyncKeyState(*vk) } as u16) & 0x8000 != 0);
        if !held {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

/// 模拟一次 Ctrl+C。
#[cfg(windows)]
fn send_ctrl_c() -> bool {
    use std::time::Duration;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VIRTUAL_KEY, VK_C, VK_CONTROL,
    };

    fn event(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        KEYBD_EVENT_FLAGS(0)
                    },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    let down = [event(VK_CONTROL, false), event(VK_C, false)];
    let up = [event(VK_C, true), event(VK_CONTROL, true)];
    let size = std::mem::size_of::<INPUT>() as i32;
    // SAFETY: `down`/`up` are properly sized INPUT arrays passed with their
    // byte length; SendInput only reads them for the duration of the call.
    unsafe {
        let sent_down = SendInput(&down, size);
        if sent_down != down.len() as u32 {
            let _ = SendInput(&up, size);
            return false;
        }
        // 按下与抬起之间留一点时间，让目标应用在消息处理时读到 Ctrl 状态。
        std::thread::sleep(Duration::from_millis(12));
        let sent_up = SendInput(&up, size);
        sent_up == up.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_simulated_copy_runs_at_a_time() {
        // 忘了上一条用例留下的状态，保证从空闲开始；所有分支都在本测试内放开。
        end();
        assert!(begin());
        assert!(!begin());
        end();
        assert!(begin());
        end();
    }

    #[cfg(windows)]
    #[test]
    fn console_detection_rejects_null_and_desktop_handles() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

        // A null handle has no class name: the FFI call must fail safely.
        assert!(!is_console_window(HWND(std::ptr::null_mut())));
        // The desktop window exists but is not a console class.
        let desktop = unsafe { GetDesktopWindow() };
        assert!(!is_console_window(desktop));
    }

    #[cfg(windows)]
    #[test]
    fn modifier_wait_honours_a_zero_timeout() {
        // With no time budget the wait must return at once instead of polling.
        assert!(!wait_modifiers_released(std::time::Duration::ZERO));
    }
}
