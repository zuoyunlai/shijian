use super::*;

/// 手机捕获状态：是否监听、当前地址、一次性配对码与已配对设备数。
#[tauri::command]
pub fn lan_status(state: State<'_, AppState>) -> crate::lan::LanStatus {
    match crate::lock(&state.lan).as_ref() {
        Some(server) => server.status(),
        None => crate::lan::LanStatus::off(),
    }
}

/// 换一枚新的配对码。已配对设备不受影响——这用来添加第二台手机，不是用来踢掉第一台。
#[tauri::command]
pub fn lan_new_pairing_code(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<crate::lan::LanStatus, String> {
    require_main(&window)?;
    let slot = crate::lock(&state.lan);
    let server = slot
        .as_ref()
        .ok_or_else(|| "手机捕获未开启 / LAN capture is off".to_string())?;
    server.new_pairing_code()
}

/// Kicks every paired device out (used when the user suspects a leaked token).
#[tauri::command]
pub fn lan_revoke_sessions(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<crate::lan::LanStatus, String> {
    require_main(&window)?;
    let slot = crate::lock(&state.lan);
    let server = slot
        .as_ref()
        .ok_or_else(|| "手机捕获未开启 / LAN capture is off".to_string())?;
    Ok(server.revoke_all_sessions())
}
