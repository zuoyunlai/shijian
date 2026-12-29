use super::*;

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    crate::lock(&state.settings).clone()
}

#[tauri::command]
pub async fn save_settings(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    settings: AppSettings,
) -> Result<(), String> {
    require_main(&window)?;
    let state = app.state::<AppState>();
    // Serialize the whole read -> dialogs/hotkeys/LAN -> disk -> commit chain
    // with `init_data_dir` (and with another save that arrives concurrently).
    let _settings_guard = state.settings_op.lock().await;
    // The settings file could not be read at startup, so the in-memory copy is
    // defaults. Writing it back would destroy the user's real configuration.
    if state
        .settings_read_failed
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(
            "设置文件这次没能读出来（可能被杀毒软件或云盘占用），为避免覆盖原有配置，暂不保存。请重启应用后再改。".into(),
        );
    }
    let old = crate::lock(&state.settings).clone();

    // (old, new) for every hotkey combination that changed.
    let changed_hotkeys: Vec<(String, String)> = [
        (old.hotkey.clone(), settings.hotkey.clone()),
        (old.clip_hotkey.clone(), settings.clip_hotkey.clone()),
        (old.lookup_hotkey.clone(), settings.lookup_hotkey.clone()),
    ]
    .into_iter()
    .filter(|(old_key, new_key)| old_key != new_key)
    .collect();

    // Validate every new combination first: that is a pure string check, so a
    // typo fails before anything is released or claimed.
    for (_, new_key) in &changed_hotkeys {
        if !crate::hotkey::validate_shortcut(new_key) {
            return Err("热键格式无效：需包含修饰键（Ctrl/Alt/Shift/Super）和至少一个按键".into());
        }
    }

    // Release the old combinations before claiming the new ones. Registering
    // first is what makes a swap fail: the combination we are about to claim is
    // still held by our own process (Ctrl+Alt+N ⇄ Ctrl+Alt+C).
    let mut released: Vec<String> = Vec::new();
    for (old_key, _) in &changed_hotkeys {
        crate::hotkey::unregister(&app, old_key);
        released.push(old_key.clone());
    }

    // Claim the new ones; on any failure put the old registrations back so the
    // user is left exactly where they started.
    let restore = |released: &[String]| {
        for key in released {
            let _ = crate::hotkey::register(&app, key);
        }
    };
    let mut registered: Vec<String> = Vec::new();
    for (_, new_key) in &changed_hotkeys {
        if let Err(err) = crate::hotkey::register(&app, new_key) {
            for key in &registered {
                crate::hotkey::unregister(&app, key);
            }
            restore(&released);
            return Err(err);
        }
        registered.push(new_key.clone());
    }

    let autostart_changed = settings.autostart != old.autostart;
    if autostart_changed && let Err(err) = crate::set_autostart(&app, settings.autostart) {
        for key in &registered {
            crate::hotkey::unregister(&app, key);
        }
        restore(&released);
        return Err(err);
    }

    // A field-by-field merge: the frontend sends the whole settings object, so
    // a stale copy could silently rewrite `data_dir` or the outbound notice
    // acks. Those two are owned by dedicated commands (`init_data_dir` and
    // `ai_accept_notice`) and are never taken from this payload.
    let merged = merge_settings_payload(&old, settings.clone());
    // The renderer only knows two locales; a stale or crafted value must not
    // reach settings.json and then blank every label on the next start.
    let mut merged = merged;
    if !merged.locale.is_empty() && merged.locale != "zh" && merged.locale != "en" {
        merged.locale = if old.locale == "zh" || old.locale == "en" {
            old.locale.clone()
        } else {
            "zh".into()
        };
    }

    // The LAN page owns a socket: start it before persisting, so a failure (no
    // LAN address, port unavailable) leaves the setting off instead of claiming
    // a listener that does not exist.
    let lan_enabled = merged.lan_capture && !old.lan_capture;
    if lan_enabled && let Err(err) = crate::start_lan_capture(&app) {
        for key in &registered {
            crate::hotkey::unregister(&app, key);
        }
        restore(&released);
        if autostart_changed {
            let _ = crate::set_autostart(&app, old.autostart);
        }
        return Err(err);
    }

    // Writing settings.json touches the disk and may be held up by antivirus
    // or a cloud-sync mount, so it runs on a worker thread.
    let save_path = app_settings::settings_path();
    let to_save = merged.clone();
    let saved: Result<(), String> = match tauri::async_runtime::spawn_blocking(move || {
        app_settings::save(&save_path, &to_save)
    })
    .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => {
            eprintln!("后台任务失败：{err}");
            Err(WORKER_FAILED.to_owned())
        }
    };
    if let Err(err) = saved {
        if lan_enabled {
            crate::stop_lan_capture(&app);
        }
        for key in &registered {
            crate::hotkey::unregister(&app, key);
        }
        restore(&released);
        if autostart_changed {
            let _ = crate::set_autostart(&app, old.autostart);
        }
        return Err(err);
    }

    // The old combinations are already released; nothing left to unregister.
    if autostart_changed {
        crate::set_autostart_checked(&app, settings.autostart);
    }
    // Turning the page off must release the port, not merely stop answering.
    if old.lan_capture && !merged.lan_capture {
        crate::stop_lan_capture(&app);
    }
    // The capture tracker consults this flag on every foreground event.
    crate::capture::set_capture_enabled(settings.capture_source);

    // The tray speaks the user's language: rebuild it when that changed.
    if merged.locale != old.locale {
        crate::refresh_tray(&app, merged.autostart, &merged.locale);
    }

    let edge_changed = settings.edge != old.edge;
    crate::lock(&state.core).set_filename_template(&merged.note_filename_template);
    *crate::lock(&state.settings) = merged.clone();

    // Window-affecting settings take effect immediately: always-on-top at once,
    // and a re-layout when the docked edge moved.
    if let Some(window) = app.get_webview_window("main") {
        // While the work window is open the panel stays non-topmost, or it
        // would float over the window the user is typing in. The stored value
        // is applied again when that window closes.
        if !crate::work::is_open(&app) {
            let _ = window.set_always_on_top(settings.always_on_top);
        }
        if edge_changed {
            let expanded = state.expanded.load(std::sync::atomic::Ordering::SeqCst);
            if let Err(err) = crate::window::apply(&window, expanded) {
                eprintln!("应用贴边方向失败：{err}");
            }
        }
    }
    Ok(())
}
