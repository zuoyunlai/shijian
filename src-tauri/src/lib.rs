pub mod agent;
mod ai;
mod audit;
#[cfg(test)]
mod bench;
mod capture;
mod classify;
#[cfg(windows)]
mod clipboard;
mod commands;
mod core;
mod dedup;
mod fsutil;
mod hotkey;
mod import;
mod index;
mod lan;
mod lookup;
mod note;
mod secret_guard;
mod session;
mod settings;
mod site_icon;
mod store;
mod vault;
mod watcher;
mod window;
mod work;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use core::Core;
use settings::AppSettings;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Listener, Manager};
use tauri_plugin_autostart::ManagerExt;

const TRAY_ID: &str = "main";
const MENU_TOGGLE: &str = "toggle-panel";
const MENU_NEW: &str = "new-note";
const MENU_NEW_CLIPBOARD: &str = "new-note-from-clipboard";
const MENU_SETTINGS: &str = "open-settings";
const MENU_AUTOSTART: &str = "autostart";
const MENU_QUIT: &str = "quit";

/// Tray menu strings for each supported locale.
struct TrayStrings {
    toggle: &'static str,
    new_note: &'static str,
    new_clipboard: &'static str,
    settings: &'static str,
    autostart: &'static str,
    quit: &'static str,
    tooltip: &'static str,
}

fn tray_strings(locale: &str) -> TrayStrings {
    match locale {
        "en" => TrayStrings {
            toggle: "Show/Hide",
            new_note: "New Note",
            new_clipboard: "New card from clipboard",
            settings: "Settings",
            autostart: "Launch at login",
            quit: "Quit",
            tooltip: "Shijian",
        },
        _ => TrayStrings {
            toggle: "展开/收起",
            new_note: "新建便签",
            new_clipboard: "从剪贴板新建卡片",
            settings: "设置",
            autostart: "开机启动",
            quit: "退出",
            tooltip: "拾笺",
        },
    }
}

/// Shared application state: settings, the core service, and the data root
/// (kept separately so directory migration can swap it in a later task).
pub struct AppState {
    pub settings: Mutex<AppSettings>,
    pub core: Mutex<Core>,
    pub root: Mutex<PathBuf>,
    /// Handle to the watcher for the current root; replaced on a data-directory
    /// switch so external changes under the new root are still picked up.
    pub watcher: Mutex<Option<watcher::WatcherHandle>>,
    /// Whether the side panel is currently expanded (vs. collapsed to the handle).
    pub expanded: AtomicBool,
    /// When the user last interacted (expanded or collapsed); the vault locks
    /// after `auto_lock_minutes` of inactivity regardless of panel state.
    pub last_activity: Mutex<Option<Instant>>,
    /// Per-role API keys for this session; empty until the user configures
    /// (or unlocks) one. Never persisted in plaintext.
    pub ai_session: Mutex<HashMap<String, ai::config::AiKey>>,
    /// The settings file could not be read at startup (antivirus, cloud sync).
    /// Saving defaults over it would destroy the real configuration, so writes
    /// are refused until a restart reads it successfully.
    pub settings_read_failed: AtomicBool,
    /// A tray quit is waiting for the editor to flush. The frontend sets this
    /// when saving fails, so the timeout thread must not exit and lose edits.
    pub quit_cancelled: AtomicBool,
    /// The note the work window is showing, if it is open. It lives here (not
    /// in either webview) because the panel and the work window have separate
    /// stores: the "one note, one editing surface" rule is decided at the
    /// single entry point that opens or retargets the window.
    pub work_note: Mutex<Option<String>>,
    /// Last known work-window rectangle, and when it was written to disk.
    pub work_geometry: Mutex<Option<work::Geometry>>,
    pub work_geometry_saved_at: Mutex<Option<Instant>>,
    /// Notes pointed at by system toasts that may still be on screen, by
    /// notification id, together with the event to emit when one is clicked
    /// (`due-todo-open` / `lan-capture-open`). Only the path is kept: the toast
    /// text is built by the frontend, and a click here must not have to read
    /// the note again.
    pub toast_targets: Mutex<Vec<(i32, String, &'static str)>>,
    /// Notification id for the next system toast; Windows reports it back when
    /// the toast is clicked, which is how a click finds its note. Shared by all
    /// toast kinds so two live toasts never share an id.
    pub toast_seq: std::sync::atomic::AtomicI32,
    /// The phone capture listener, when it is switched on. `None` means the port
    /// is closed — the server is stopped and dropped, not merely flagged.
    pub lan: Mutex<Option<lan::LanServer>>,
    /// The Agent credential proxy, when it is switched on. `None` means no
    /// loopback port is listening: the server is stopped, the token file is
    /// gone, and nothing in this process can hand out a secret.
    pub agent: Mutex<Option<commands::AgentRuntime>>,
    /// Recently opened notes, newest first. The lookup window puts them on
    /// top so the常用便签 are one keystroke away.
    pub recent_notes: Mutex<Vec<String>>,
    /// Per-request cancellation flag for the active chat stream. A single
    /// shared bool meant a new stream reset the previous stream's cancel state,
    /// and cancelling one request could cancel another.
    pub ai_stream_cancel: Mutex<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    /// Serializes every operation that reads-then-writes the settings file or
    /// switches the data root. `save_settings` and `init_data_dir` both await
    /// disk/worker work between reading the old settings and committing the
    /// new ones; without a shared gate an older snapshot can overwrite the new
    /// `data_dir` (or lose other fields) while Core/watcher already point at
    /// the new root.
    pub settings_op: tokio::sync::Mutex<()>,
}

/// Handle to the tray's checkable autostart item so settings changes made from
/// the settings screen can keep the menu in sync.
struct TrayMenu {
    autostart: CheckMenuItem<tauri::Wry>,
}

/// Takes a lock, recovering it if a previous holder panicked.
///
/// `Mutex::lock().unwrap()` turns one panic while holding the lock into a
/// permanent one: the mutex is poisoned, and every later command panics too,
/// so a single bad note file could take the whole app down until a restart.
/// The data behind these locks is plain state, not a multi-step invariant, so
/// recovering the guard is safe and far better than bricking the panel.
pub fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            eprintln!("互斥锁曾被 panic 污染，已恢复继续使用");
            poisoned.into_inner()
        }
    }
}

/// The data directory from settings, falling back to `Documents/StickyNotes`.
fn data_root(settings: &AppSettings) -> PathBuf {
    match settings
        .data_dir
        .as_deref()
        .filter(|dir| !dir.trim().is_empty())
    {
        Some(dir) => PathBuf::from(dir),
        None => dirs::document_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("StickyNotes"),
    }
}

/// `%LOCALAPPDATA%/suishouji/index.sqlite` (via `dirs::cache_dir()`), falling
/// back to the config directory when no cache directory is available.
fn index_path() -> PathBuf {
    dirs::cache_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("suishouji")
        .join("index.sqlite")
}

/// Moves the index out of the roaming config directory into the local cache
/// directory once. The index is a cache (and can hold plaintext bodies of
/// plaintext notes before they are encrypted); keeping it in LocalAppData also
/// stops roaming-profile backup tools from carrying it around.
fn migrate_legacy_index() {
    let Some(config) = dirs::config_dir() else {
        return;
    };
    let Some(cache) = dirs::cache_dir() else {
        return;
    };
    let legacy_dir = config.join("suishouji");
    let target_dir = cache.join("suishouji");
    if legacy_dir == target_dir {
        return;
    }
    let _ = std::fs::create_dir_all(&target_dir);
    for suffix in ["", "-wal", "-shm"] {
        let from = legacy_dir.join(format!("index.sqlite{suffix}"));
        if !from.exists() {
            continue;
        }
        let to = target_dir.join(format!("index.sqlite{suffix}"));
        if !to.exists() && std::fs::rename(&from, &to).is_err() {
            if std::fs::copy(&from, &to).is_ok() {
                let _ = std::fs::remove_file(&from);
            }
        } else if to.exists() {
            let _ = std::fs::remove_file(&from);
        }
    }
}

/// (Re)start the filesystem watcher for `root`, stopping the previous one.
/// The watcher rebuilds the index and tells the frontend to reload whenever the
/// data folder changes outside this app (sync, another editor), and imports
/// files dropped into `inbox/`.
pub(crate) fn watch_root(app: &AppHandle, root: PathBuf) {
    let handle = app.clone();
    let inbox = root.join(store::INBOX_DIR);
    let watcher = watcher::start_watcher(
        root,
        // Hidden entries inside a watched directory are storage noise.
        |path: &std::path::Path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        },
        move |paths| {
            // Our own autosaves/renames are already reflected in the index;
            // reacting to them would rebuild and reload on every keystroke burst.
            let mut self_write = false;
            let mut deferred = 0usize;
            if let Some(state) = handle.try_state::<AppState>() {
                // crate::lock 而非裸 lock()：任一持锁 panic 会污染互斥锁，裸
                // lock() 随后永久返回 Err，watcher 从此静默失效（不再重建索引、
                // 不再导入 inbox），直到重启（#7）。
                let mut core = crate::lock(&state.core);
                if core.is_self_write(&paths) {
                    self_write = true;
                } else {
                    // A file dropped into `inbox/` is input, not a note yet.
                    if paths.iter().any(|path| path.starts_with(&inbox)) {
                        let report = core.import_inbox(crate::core::INBOX_STABLE_AGE);
                        deferred = report.deferred;
                        for issue in &report.issues {
                            eprintln!("inbox 未导入 {}：{}", issue.file, issue.reason);
                        }
                    }
                    core.reconcile_external_changes(&paths);
                }
            }
            if !self_write {
                let _ = handle.emit("notes-changed", ());
                if deferred > 0 {
                    schedule_inbox_retry(handle.clone(), 1);
                }
            }
        },
    );
    if let Some(state) = app.try_state::<AppState>()
        && let Some(previous) = crate::lock(&state.watcher).replace(watcher)
    {
        previous.stop();
    }
}

/// Re-runs the inbox sweep after a deferred file has had time to settle.
///
/// The watcher reports one debounced batch; a file that was still being written
/// at that moment would otherwise wait for the next external change. Attempts
/// are capped so a continuously written file cannot spawn retries forever.
pub(crate) fn schedule_inbox_retry(app: AppHandle, attempt: u8) {
    const MAX_ATTEMPTS: u8 = 3;
    if attempt > MAX_ATTEMPTS {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(crate::core::INBOX_STABLE_AGE + std::time::Duration::from_millis(500));
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        // 同 watcher：用 crate::lock 恢复被 panic 污染的锁，避免导入重试
        // 在第一次持锁 panic 之后永久静默（#7）。
        let report = {
            let mut core = crate::lock(&state.core);
            let report = core.import_inbox(crate::core::INBOX_STABLE_AGE);
            for issue in &report.issues {
                eprintln!("inbox 未导入 {}：{}", issue.file, issue.reason);
            }
            report
        };
        let (imported, deferred) = (report.imported, report.deferred);
        if imported > 0 {
            let _ = app.emit("notes-changed", ());
        }
        if deferred > 0 {
            schedule_inbox_retry(app, attempt + 1);
        }
    });
}

/// Show, unminimize and focus the main panel window.
fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Records user activity so the auto-lock timer restarts from now.
pub fn touch_activity(state: &AppState) {
    *crate::lock(&state.last_activity) = Some(Instant::now());
}

/// Bring the panel forward and ask the frontend to react to `event`.
fn show_and_emit(app: &AppHandle, event: &str) {
    if let Some(state) = app.try_state::<AppState>() {
        touch_activity(&state);
    }
    show_main_window(app);
    let _ = app.emit(event, ());
}

/// 剪藏热键：先在前台应用里模拟复制当前选区，再滑出面板剪藏剪贴板。
///
/// 复制放在后台线程里，不阻塞事件循环；模拟按键若再次命中热键回调，会被
/// `capture::selection::begin` 的闸门忽略。
fn clip_selection_then_show(app: &AppHandle) {
    if !crate::capture::selection::begin() {
        return;
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        crate::capture::selection::copy_foreground_selection();
        let emitter = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            show_and_emit(&emitter, "new-note-from-clipboard-requested");
        });
        // 模拟按键可能在事件循环处理前再触发一次回调，稍后再放开闸门。
        std::thread::sleep(std::time::Duration::from_millis(180));
        crate::capture::selection::end();
    });
}

/// Locks the vault once the user has been inactive for the configured delay,
/// whether the panel is collapsed or expanded. Also receives OS lock/suspend
/// events from `session`, which lock immediately.
fn start_auto_lock_thread(app: AppHandle) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            // One critical section: reading the timer and locking the vault
            // must not race a fresh unlock/activity ping. Lock order is always
            // core → last_activity.
            let locked = {
                let mut core = crate::lock(&state.core);
                let activity = *crate::lock(&state.last_activity);
                let minutes = crate::lock(&state.settings).auto_lock_minutes;
                let unlocked = core.vault.is_unlocked();
                if vault::timer::should_auto_lock(unlocked, activity, Instant::now(), minutes) {
                    core.lock();
                    true
                } else {
                    false
                }
            };
            if locked {
                // Auto-lock must also drop every role's in-memory key.
                crate::lock(&state.ai_session).clear();
                // A second webview showing the same note holds decrypted text:
                // closing it is the only way to be sure nothing readable stays
                // on screen after the vault locks.
                work::close(&app);
                let _ = app.emit("vault-locked", ());
            }
        }
    });
}

/// Prunes `.history` once an hour while the app runs.
///
/// Startup covers a machine that was off for weeks; this covers a long session.
/// A failed pass is silent: retention is housekeeping and must never interrupt
/// the user or the save path that produced the versions.
fn start_history_purge_thread(app: AppHandle) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3_600));
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let dropped = crate::lock(&state.core).purge_history();
            if dropped > 0 {
                eprintln!("已按保留规则清理 {dropped} 个历史版本");
            }
        }
    });
}

/// Enable or disable launch-at-login, surfacing a readable error.
pub(crate) fn set_autostart(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let manager = app.autolaunch();
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    result.map_err(|err| format!("设置开机启动失败：{err}"))
}

/// Keep the tray's "开机启动" check mark in sync with the stored setting.
pub(crate) fn set_autostart_checked(app: &AppHandle, checked: bool) {
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let _ = menu.autostart.set_checked(checked);
    }
}

/// Flip the autostart setting from the tray menu and persist it.
fn toggle_autostart_from_tray(app: &AppHandle) {
    // Run asynchronously so the toggle shares `settings_op` with
    // `save_settings` / `init_data_dir`: writing settings.json from this
    // read-modify-write without that gate could lose a concurrent field.
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<AppState>();
        let _guard = state.settings_op.lock().await;
        if state.settings_read_failed.load(Ordering::SeqCst) {
            // The in-memory settings are defaults; saving them would destroy
            // the real file the startup read could not open.
            let stored = crate::lock(&state.settings).autostart;
            set_autostart_checked(&handle, stored);
            eprintln!("设置文件未能读取，暂不保存开机启动设置");
            return;
        }
        let mut current = crate::lock(&state.settings).clone();
        let enabled = !current.autostart;
        if let Err(err) = set_autostart(&handle, enabled) {
            eprintln!("{err}");
            set_autostart_checked(&handle, current.autostart);
            return;
        }
        current.autostart = enabled;
        match settings::save(&settings::settings_path(), &current) {
            Ok(()) => {
                *crate::lock(&state.settings) = current;
                set_autostart_checked(&handle, enabled);
            }
            Err(err) => {
                eprintln!("保存设置失败：{err}");
                // Roll the OS autostart entry back so it matches what is saved.
                let _ = set_autostart(&handle, !enabled);
                set_autostart_checked(&handle, !enabled);
            }
        }
    });
}

/// Builds the tray menu for `locale`.
fn build_tray_menu(
    app: &AppHandle,
    autostart: bool,
    locale: &str,
) -> tauri::Result<(Menu<tauri::Wry>, CheckMenuItem<tauri::Wry>)> {
    let s = tray_strings(locale);
    let toggle = MenuItem::with_id(app, MENU_TOGGLE, s.toggle, true, None::<&str>)?;
    let new_note = MenuItem::with_id(app, MENU_NEW, s.new_note, true, None::<&str>)?;
    let new_clipboard =
        MenuItem::with_id(app, MENU_NEW_CLIPBOARD, s.new_clipboard, true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, MENU_SETTINGS, s.settings, true, None::<&str>)?;
    let autostart_item = CheckMenuItem::with_id(
        app,
        MENU_AUTOSTART,
        s.autostart,
        true,
        autostart,
        None::<&str>,
    )?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, s.quit, true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &toggle,
            &new_note,
            &new_clipboard,
            &settings_item,
            &autostart_item,
            &separator,
            &quit,
        ],
    )?;
    Ok((menu, autostart_item))
}

/// Build the tray icon with its six-item menu.
fn create_tray(app: &AppHandle, autostart: bool, locale: &str) -> tauri::Result<()> {
    let (menu, autostart_item) = build_tray_menu(app, autostart, locale)?;
    let tooltip = tray_strings(locale).tooltip;

    // `manage` replaces an already-managed state, so a rebuild does not need
    // to unmanage first.
    app.manage(TrayMenu {
        autostart: autostart_item,
    });

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip(tooltip)
        .on_menu_event(|app, event| match event.id.as_ref() {
            MENU_TOGGLE => show_and_emit(app, "toggle-panel-requested"),
            MENU_NEW => show_and_emit(app, "new-note-requested"),
            MENU_NEW_CLIPBOARD => show_and_emit(app, "new-note-from-clipboard-requested"),
            MENU_SETTINGS => show_and_emit(app, "open-settings-requested"),
            MENU_AUTOSTART => toggle_autostart_from_tray(app),
            MENU_QUIT => {
                // Give the frontend time to flush unsaved editor changes before
                // exiting. If the save fails it calls `cancel_quit`, and the
                // timeout thread leaves the app running so nothing is lost.
                app.state::<AppState>()
                    .quit_cancelled
                    .store(false, Ordering::SeqCst);
                let _ = app.emit("quit-requested", ());
                let handle = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    if let Some(state) = handle.try_state::<AppState>()
                        && state.quit_cancelled.load(Ordering::SeqCst)
                    {
                        return;
                    }
                    // Quitting must not leave a listener behind, even for the
                    // moment the process needs to unwind.
                    stop_lan_capture(&handle);
                    handle.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                // Collapsed means only the 12px handle is on screen; a plain
                // "show" would look like nothing happened, so expand instead.
                if app.state::<AppState>().expanded.load(Ordering::SeqCst) {
                    show_main_window(app);
                } else {
                    show_and_emit(app, "toggle-panel-requested");
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

/// Rebuilds the tray menu in the current language.
///
/// Called after the user changes the language: a tray that still speaks the
/// old language is the most visible sign that the setting did not apply.
pub(crate) fn refresh_tray(app: &AppHandle, autostart: bool, locale: &str) {
    let Ok((menu, autostart_item)) = build_tray_menu(app, autostart, locale) else {
        return;
    };
    app.manage(TrayMenu {
        autostart: autostart_item,
    });
    // The tray icon itself stays; only its menu and tooltip are swapped.
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if let Err(err) = tray.set_menu(Some(menu)) {
            eprintln!("更新托盘菜单失败：{err}");
        }
        let _ = tray.set_tooltip(Some(tray_strings(locale).tooltip));
    }
}

/// Starts the phone capture page for the current data root.
///
/// Idempotent: the listener lives in `AppState`, so a repeated "on" cannot open
/// a second socket. Failures are returned to the settings save rather than
/// swallowed — a switch that says "on" while nothing is listening is worse than
/// an error message.
pub(crate) fn start_lan_capture(app: &AppHandle) -> Result<(), String> {
    if crate::lock(&app.state::<AppState>().lan).is_some() {
        return Ok(());
    }
    let interface = lan::discover().ok_or_else(|| {
        "没有找到局域网 IPv4 地址，请先连上 Wi-Fi 或网线 / no LAN IPv4 address found; connect to Wi-Fi or Ethernet first"
            .to_string()
    })?;
    let handle = app.clone();
    // The page writes through the same core call the inbox uses; the event makes
    // the panel reload so the note is visible without waiting for the watcher.
    let sink: lan::NoteSink = std::sync::Arc::new(move |text: &str| {
        let state = handle.state::<AppState>();
        let outcome = crate::lock(&state.core).import_lan_capture(text);
        if let Ok(crate::core::LanCapture::Created { rel_path }) = &outcome {
            let _ = handle.emit("notes-changed", ());
            // 手机剪藏不抢走当前编辑面；主面板收到后走同一条采集理解通路。
            let _ = handle.emit("lan-capture-saved", rel_path.clone());
        }
        outcome
    });
    let server = lan::LanServer::start(interface, sink)?;
    *crate::lock(&app.state::<AppState>().lan) = Some(server);
    Ok(())
}

/// Stops the page and releases the port.
///
/// The server is taken out of the state *before* it is stopped, so the join
/// never happens while that mutex is held: a request in flight holds the core
/// lock, and a command that needed both would otherwise deadlock.
pub(crate) fn stop_lan_capture(app: &AppHandle) {
    let previous = {
        let state = app.state::<AppState>();
        let mut slot = crate::lock(&state.lan);
        slot.take()
    };
    if let Some(mut server) = previous {
        server.stop();
    }
}

/// The dev server port, read from `tauri.conf.json`.
///
/// The same file is the source of truth for Vite (see `vite.config.js`), so the
/// navigation guard and the dev server can never disagree about the port — a
/// mismatch aborts the initial navigation and leaves the panel blank.
fn dev_server_port() -> Option<u16> {
    static PORT: std::sync::OnceLock<Option<u16>> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).ok()?;
        let dev_url = config.get("build")?.get("devUrl")?.as_str()?;
        tauri::Url::parse(dev_url).ok()?.port()
    })
}

/// Only the app's own frontend and Tauri's asset protocol may load in the
/// webview. External links are handed to the OS by the opener plugin, so a
/// link in the Markdown preview can never replace the panel UI.
fn allowed_navigation(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" | "asset" | "about" => true,
        _ => {
            let host = url.host_str().unwrap_or_default();
            if host.eq_ignore_ascii_case("tauri.localhost")
                || host.eq_ignore_ascii_case("asset.localhost")
            {
                return true;
            }
            // `tauri dev` serves the frontend from Vite (and its HMR client)
            // on these local ports; production never allows remote origins.
            if cfg!(debug_assertions) {
                let dev_host = host.eq_ignore_ascii_case("localhost")
                    || host.eq_ignore_ascii_case("127.0.0.1");
                let Some(dev_port) = dev_server_port() else {
                    return false;
                };
                // The HMR socket sits on the next port up.
                return dev_host
                    && matches!(url.port(), Some(port) if port == dev_port || port == dev_port + 1);
            }
            false
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // MUST stay the first plugin: it needs to win the race for the single
        // instance lock before the rest of the app starts.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_and_emit(app, "toggle-panel-requested");
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        return;
                    }
                    // Every hotkey shares one handler, so the combination
                    // decides what happens. The settings hold the only copy of
                    // each combination; see `hotkey::is_clip_combo`.
                    if hotkey::is_lookup_combo(app, shortcut) {
                        if let Err(err) = lookup::toggle(app) {
                            eprintln!("打开查找窗失败：{err}");
                        }
                    } else if hotkey::is_clip_combo(app, shortcut) {
                        clip_selection_then_show(app);
                    } else {
                        show_and_emit(app, "new-note-requested");
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        // Auto-update: the signature is verified against the public key in
        // tauri.conf.json before anything is installed.
        .plugin(tauri_plugin_updater::Builder::new().build())
        // System notifications for due todos. The frontend owns the reminder
        // rules; this plugin only draws the toast and reports the click back.
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("navigation-guard")
                .on_navigation(|_webview, url| allowed_navigation(url))
                .build(),
        )
        .setup(|app| {
            // A settings file that cannot be read right now (antivirus, cloud sync) must
            // not silently become defaults that the next save then writes over.
            let (settings, settings_read_failed) =
                match settings::try_load(&settings::settings_path()) {
                    Ok(settings) => (settings, false),
                    Err(err) => {
                        eprintln!("{err}；本次使用默认设置，并拒绝保存以免覆盖原有配置。");
                        (settings::AppSettings::default(), true)
                    }
                };
            let root = data_root(&settings);
            std::fs::create_dir_all(&root)?;
            // The Markdown preview loads `attachments/...` through
            // `convertFileSrc`; scope the asset protocol strictly to
            // `attachments/` so `vault.json`, `ai.json.enc` and raw notes stay
            // unreachable via `asset://`.
            let attachments_dir = root.join("attachments");
            let _ = std::fs::create_dir_all(&attachments_dir);
            // Create the inbox up front so external tools can find it even
            // before the watcher starts.
            let _ = std::fs::create_dir_all(root.join(store::INBOX_DIR));
            if let Err(err) = app
                .asset_protocol_scope()
                .allow_directory(&attachments_dir, true)
            {
                eprintln!("允许附件目录访问失败：{err}");
            }
            migrate_legacy_index();
            let mut core = Core::open(&root, &index_path()).map_err(|err| err.to_string())?;
            core.set_filename_template(&settings.note_filename_template);
            // Opt-in trash retention: 0 keeps everything forever.
            let purged = core.purge_old_trash(u64::from(settings.trash_purge_days));
            if purged > 0 {
                eprintln!("已按保留期清理 {purged} 条回收站便签");
            }
            // Version history is pruned on the same schedule as the trash:
            // once at startup and then hourly (see `start_history_purge_thread`).
            let dropped_versions = core.purge_history();
            if dropped_versions > 0 {
                eprintln!("已按保留规则清理 {dropped_versions} 个历史版本");
            }
            // Run once at startup: files may have been dropped into `inbox/`
            // while the app was closed. The watcher handles later arrivals.
            let inbox_report = core.import_inbox(crate::core::INBOX_STABLE_AGE);
            if inbox_report.imported > 0 {
                eprintln!("已从 inbox 导入 {} 条便签", inbox_report.imported);
            }
            for issue in &inbox_report.issues {
                eprintln!("inbox 未导入 {}：{}", issue.file, issue.reason);
            }
            let handle = app.handle().clone();
            let always_on_top = settings.always_on_top;
            let capture_source = settings.capture_source;
            let lan_capture = settings.lan_capture;

            if let Err(err) = set_autostart(&handle, settings.autostart) {
                eprintln!("{err}");
            }
            if hotkey::validate_shortcut(&settings.hotkey) {
                if let Err(err) = hotkey::register(&handle, &settings.hotkey) {
                    eprintln!("{err}");
                }
            } else {
                eprintln!("全局热键无效：{}", settings.hotkey);
            }
            // The clip hotkey is optional comfort: a conflict (another app owns
            // the combination) must not stop the app from starting.
            if hotkey::validate_shortcut(&settings.clip_hotkey) {
                if let Err(err) = hotkey::register(&handle, &settings.clip_hotkey) {
                    eprintln!("{err}");
                }
            } else {
                eprintln!("剪藏热键无效：{}", settings.clip_hotkey);
            }
            // The lookup hotkey opens the quick-lookup window. Same rule: a
            // conflict is a comfort, not a reason to refuse to start.
            if hotkey::validate_shortcut(&settings.lookup_hotkey) {
                if let Err(err) = hotkey::register(&handle, &settings.lookup_hotkey) {
                    eprintln!("{err}");
                }
            } else {
                eprintln!("查找热键无效：{}", settings.lookup_hotkey);
            }
            create_tray(&handle, settings.autostart, &settings.locale)?;

            // A click on a "task due" toast opens the note it was about. Only
            // notifications shown after a handler exists report clicks, so this
            // has to be registered before the first due scan can run.
            let toast_handle = handle.clone();
            if let Err(err) = tauri_plugin_notification::NotificationExt::notification(&handle)
                .on_action(move |performed| {
                    if performed.action_id() != "tap" {
                        return;
                    }
                    let Some(id) = performed.notification().map(|note| note.id()) else {
                        return;
                    };
                    let Some(state) = toast_handle.try_state::<AppState>() else {
                        return;
                    };
                    // One shot: the same toast cannot open a note twice.
                    let target = {
                        let mut toasts = crate::lock(&state.toast_targets);
                        toasts
                            .iter()
                            .position(|(other, _, _)| *other == id)
                            .map(|index| toasts.remove(index))
                    };
                    let Some((_, rel_path, event)) = target else {
                        return;
                    };
                    touch_activity(&state);
                    show_main_window(&toast_handle);
                    let _ = toast_handle.emit(event, rel_path);
                })
            {
                eprintln!("注册通知点击处理失败：{err}");
            }

            app.manage(AppState {
                settings: Mutex::new(settings),
                core: Mutex::new(core),
                root: Mutex::new(root),
                watcher: Mutex::new(None),
                expanded: AtomicBool::new(false),
                last_activity: Mutex::new(None),
                ai_session: Mutex::new(HashMap::new()),
                settings_read_failed: AtomicBool::new(settings_read_failed),
                quit_cancelled: AtomicBool::new(false),
                work_note: Mutex::new(None),
                work_geometry: Mutex::new(None),
                work_geometry_saved_at: Mutex::new(None),
                toast_targets: Mutex::new(Vec::new()),
                toast_seq: std::sync::atomic::AtomicI32::new(1),
                lan: Mutex::new(None),
                agent: Mutex::new(None),
                recent_notes: Mutex::new(Vec::new()),
                ai_stream_cancel: Mutex::new(None),
                settings_op: tokio::sync::Mutex::new(()),
            });

            // External edits (another device syncing the folder, an outside
            // editor) invalidate the in-memory index. Rebuild it from disk and
            // tell the frontend to reload. The watcher thread outlives setup.
            let watch_path = crate::lock(&app.state::<AppState>().root).clone();
            watch_root(&handle, watch_path);
            if inbox_report.deferred > 0 {
                schedule_inbox_retry(handle.clone(), 1);
            }
            // Opt-in and off by default. A machine with no LAN address is the
            // normal case here (no Wi-Fi, no cable), so this only logs: the
            // settings screen reports the same reason when the user asks.
            if lan_capture && let Err(err) = start_lan_capture(&handle) {
                eprintln!("手机捕获未能开启：{err}");
            }

            // The window starts hidden; park it on its edge as a collapsed
            // handle before showing it.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_always_on_top(always_on_top);
                if let Err(err) = window::apply(&window, false) {
                    eprintln!("定位侧板窗口失败：{err}");
                }
                let _ = window.show();
            }

            // Tray, single-instance relaunch and the window itself all ask for
            // a toggle through this event.
            let toggle_handle = handle.clone();
            app.listen("toggle-panel-requested", move |_event| {
                window::toggle(&toggle_handle);
            });

            // Track the foreground window so new notes remember where they
            // came from. The thread outlives setup; while 捕获来源 is off the
            // hook callback records nothing.
            capture::set_capture_enabled(capture_source);
            capture::start_tracker();

            start_auto_lock_thread(handle);
            start_history_purge_thread(app.handle().clone());
            session::start(app.handle());

            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Both handlers below belong to the panel window: the work window
            // is positioned by the user and must never be re-laid out by the
            // panel's edge geometry.
            tauri::WindowEvent::Focused(false) if window.label() == "main" => {
                window::on_focus_lost(window)
            }
            tauri::WindowEvent::ScaleFactorChanged { .. } if window.label() == "main" => {
                window::reapply(window)
            }
            // The window's own close (Alt+F4, taskbar) must flush first: the
            // frontend saves, then calls `close_work_window`.
            tauri::WindowEvent::CloseRequested { api, .. } if window.label() == work::LABEL => {
                api.prevent_close();
                let _ = window.emit("work-close-requested", ());
            }
            tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_)
                if window.label() == work::LABEL =>
            {
                work::remember(window)
            }
            tauri::WindowEvent::Destroyed if window.label() == work::LABEL => {
                work::on_destroyed(window.app_handle())
            }
            // The lookup window hides itself when it loses focus: a floating
            // panel left behind other windows is just clutter.
            tauri::WindowEvent::Focused(false) if window.label() == lookup::LABEL => {
                lookup::on_focus_lost(window.app_handle())
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_notes,
            commands::list_note_page,
            commands::note_tag_vocabulary,
            commands::get_note,
            commands::reveal_secret_preview,
            commands::agent_start,
            commands::agent_stop,
            commands::agent_status,
            commands::agent_decide,
            commands::agent_pending_requests,
            commands::agent_fulfill_request,
            commands::agent_reject_request,
            commands::agent_list_aliases,
            commands::agent_add_alias,
            commands::create_agent_alias,
            commands::agent_remove_alias,
            commands::audit_list,
            commands::audit_clear,
            commands::recent_notes,
            commands::toggle_lookup,
            commands::close_lookup,
            work::open_note_from_lookup,
            commands::create_note,
            commands::create_encrypted_note,
            commands::create_template_note,
            commands::site_icon,
            commands::link_preview,
            commands::duplicate_note,
            commands::save_note,
            commands::discard_empty_note,
            commands::purge_empty_notes,
            commands::save_pasted_image,
            commands::attachment_data_url,
            commands::ack_duplicate,
            commands::delete_note,
            commands::list_trash,
            commands::restore_note,
            commands::purge_trash_entry,
            commands::note_history,
            commands::note_history_read,
            commands::note_history_delete,
            commands::note_history_clear,
            commands::search_notes,
            commands::resolve_note_link,
            commands::review_digest,
            commands::review_mark_opened,
            commands::review_snooze,
            commands::notify_due_todo,
            commands::notify_lan_capture,
            commands::duplicate_groups,
            commands::vault_status,
            commands::vault_set_password,
            commands::vault_generate_recovery_key,
            commands::vault_add_recovery_key,
            commands::vault_unlock,
            commands::vault_lock,
            commands::vault_change_password,
            commands::encrypt_note,
            commands::decrypt_note,
            commands::batch_encrypt,
            commands::batch_decrypt,
            commands::copy_sensitive,
            commands::get_settings,
            commands::save_settings,
            commands::lan_status,
            commands::lan_new_pairing_code,
            commands::lan_revoke_sessions,
            commands::clipboard_source,
            commands::clipboard_excerpt,
            commands::default_data_dir,
            commands::scan_data_dir,
            commands::scan_health,
            commands::health_snapshot,
            commands::rebuild_index,
            commands::import_inbox,
            commands::snt_probe,
            commands::snt_import,
            commands::init_data_dir,
            commands::finish_quit,
            commands::cancel_quit,
            commands::touch_activity,
            ai::commands::ai_status,
            ai::commands::ai_accept_notice,
            ai::commands::ai_set_key,
            ai::commands::ai_clear_key,
            ai::commands::ai_test,
            ai::commands::ai_chat,
            ai::commands::ai_cancel_stream,
            ai::commands::ai_organize,
            ai::commands::ai_extract_todos,
            ai::commands::ai_scan_todos,
            ai::commands::ai_classify,
            ai::commands::ai_capture_blurb,
            ai::commands::ai_translate,
            ai::commands::ai_test_embedding,
            ai::commands::semantic_status,
            ai::commands::semantic_reindex,
            ai::commands::semantic_update,
            ai::commands::semantic_search,
            window::set_panel_expanded,
            window::panel_expanded,
            work::open_work_window,
            work::work_window_note,
            work::close_work_window,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    // 这个守护只在 debug 构建里放行 dev server；release 下 localhost:1420 本来
    // 就不该被允许，测试随构建类型一起取舍（`cargo test --release` 会跑到这里）。
    #[cfg(debug_assertions)]
    #[test]
    fn the_dev_server_origin_is_allowed_in_debug_builds() {
        // The guard used to hardcode the dev ports while Vite configured them
        // separately, so moving the port silently aborted the initial
        // navigation and left the panel blank. Both now read tauri.conf.json.
        let port = dev_server_port().expect("dev port from tauri.conf.json");
        assert_ne!(port, 0);

        let dev_url = format!("http://localhost:{port}/");
        assert!(
            allowed_navigation(&tauri::Url::parse(&dev_url).unwrap()),
            "the dev server itself must be allowed"
        );

        // The HMR socket sits on the next port up.
        let hmr_url = format!("http://localhost:{}/", port + 1);
        assert!(allowed_navigation(&tauri::Url::parse(&hmr_url).unwrap()));

        // 127.0.0.1 is the other name for the same server.
        let loopback = format!("http://127.0.0.1:{port}/");
        assert!(allowed_navigation(&tauri::Url::parse(&loopback).unwrap()));
    }

    #[test]
    fn remote_origins_are_never_allowed() {
        for url in [
            "https://example.com/",
            "http://evil.test:14200/",
            "file:///C:/Windows/System32/",
        ] {
            let parsed = tauri::Url::parse(url).unwrap();
            assert!(
                !allowed_navigation(&parsed),
                "{url} must not be allowed to replace the panel"
            );
        }
    }

    #[test]
    fn the_apps_own_schemes_are_allowed() {
        for url in [
            "tauri://localhost/",
            "asset://localhost/x.png",
            "about:blank",
        ] {
            let parsed = tauri::Url::parse(url).unwrap();
            assert!(allowed_navigation(&parsed), "{url} must be allowed");
        }
    }
}
