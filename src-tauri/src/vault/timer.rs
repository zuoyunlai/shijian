//! 自动锁定与敏感剪贴板清理的纯计时判断。

use std::time::{Duration, Instant};

/// 上次用户活动后经过 `minutes` 分钟即应自动锁定（面板展开或收起都适用）。
/// 未解锁、从未开始计时或 `minutes == 0` 之外的边界由调用方保证。
pub fn should_auto_lock(
    unlocked: bool,
    last_activity: Option<Instant>,
    now: Instant,
    minutes: u32,
) -> bool {
    // 0 means "never"; without this, the threshold was zero and a
    // hand-edited setting locked the vault within one timer tick.
    if !unlocked || minutes == 0 {
        return false;
    }
    let Some(start) = last_activity else {
        return false;
    };
    now.saturating_duration_since(start) >= Duration::from_secs(u64::from(minutes) * 60)
}

/// 仅当剪贴板内容仍是我们写入的原文时才清空（空文本无需清理）。
pub fn should_clear_clipboard(original: &str, current: &str) -> bool {
    !original.is_empty() && original == current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_lock_thresholds() {
        let t0 = Instant::now();
        assert!(should_auto_lock(
            true,
            Some(t0),
            t0 + Duration::from_secs(301),
            5
        ));
        assert!(!should_auto_lock(
            true,
            Some(t0),
            t0 + Duration::from_secs(299),
            5
        ));
        assert!(!should_auto_lock(
            false,
            Some(t0),
            t0 + Duration::from_secs(999),
            5
        ));
        assert!(!should_auto_lock(
            true,
            None,
            t0 + Duration::from_secs(999),
            5
        ));
        // Exactly at the threshold locks.
        assert!(should_auto_lock(
            true,
            Some(t0),
            t0 + Duration::from_secs(300),
            5
        ));
        // 0 disables auto-lock entirely.
        assert!(!should_auto_lock(
            true,
            Some(t0),
            t0 + Duration::from_secs(86_400),
            0
        ));
    }

    #[test]
    fn clipboard_clears_only_unchanged() {
        assert!(should_clear_clipboard("tok", "tok"));
        assert!(!should_clear_clipboard("tok", "other"));
        assert!(!should_clear_clipboard("", ""));
    }
}
