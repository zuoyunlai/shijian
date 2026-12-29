//! 审计台账的命令层。
//!
//! 只有读与清空两件事：台账由各个业务点自己写，用户在这里看与清。

/// 最近的一条审计记录（给设置页显示）。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntryDto {
    pub at: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// 读最近的审计记录，新的在前。
#[tauri::command]
pub fn audit_list(limit: Option<usize>) -> Vec<AuditEntryDto> {
    let limit = limit.unwrap_or(100).clamp(1, 500);
    crate::audit::list(limit)
        .into_iter()
        .map(|entry| AuditEntryDto {
            at: entry.at,
            action: entry.action,
            target: entry.target,
        })
        .collect()
}

/// 清空审计台账。
#[tauri::command]
pub fn audit_clear() -> Result<(), String> {
    crate::audit::clear()
}
