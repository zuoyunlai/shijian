// Timestamps, in one place.
//
// Everything stored in a note (created/updated/deleted) is an RFC3339 string
// written by this module and nowhere else. That matters because note lists are
// ordered by comparing those strings lexicographically (core/search.rs); a
// format with variable-width fields would silently reorder the timeline.
//
// The format is deliberately fixed at millisecond precision in UTC:
//
//   2026-12-14T05:07:03.123Z
//
// Equal-width fields keep string order equal to chronological order, and UTC
// avoids the daylight-saving gaps a local offset would introduce.

use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;

/// Millisecond precision on purpose: see the module comment.
const PRINTER: DateTimePrinter = DateTimePrinter::new().precision(Some(3));

/// The current instant, as the stored timestamp format.
pub fn now_rfc3339() -> String {
    stamp(Timestamp::now())
}

/// A stored-format timestamp for an instant given in epoch milliseconds.
///
/// `None` when the value cannot be represented (out of the supported range),
/// which callers treat as "no usable timestamp" rather than a bad string.
pub fn rfc3339_from_millis(millis: i64) -> Option<String> {
    Timestamp::from_millisecond(millis).ok().map(stamp)
}

/// A stored-format timestamp for a filesystem time.
///
/// Times before 1970 (a corrupt or future-dated file) clamp to the epoch: the
/// alternative is refusing to list a note that exists on disk.
pub fn rfc3339_from_system_time(time: SystemTime) -> String {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => rfc3339_from_millis(i64::try_from(after.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or_else(now_rfc3339),
        Err(_) => rfc3339_from_millis(0).unwrap_or_else(now_rfc3339),
    }
}

fn stamp(timestamp: Timestamp) -> String {
    PRINTER.timestamp_to_string(&timestamp)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stored shape is fixed: `YYYY-MM-DDTHH:MM:SS.mmmZ`, nothing else.
    ///
    /// Note lists are sorted by comparing these strings, so this test is the
    /// thing that stops a format change from silently reordering the timeline.
    #[test]
    fn stored_format_is_fixed_width() {
        let value = now_rfc3339();
        assert_eq!(value.len(), 24, "unexpected width: {value}");
        for (index, ch) in value.chars().enumerate() {
            match index {
                4 | 7 => assert_eq!(ch, '-', "{value}"),
                10 => assert_eq!(ch, 'T', "{value}"),
                13 | 16 => assert_eq!(ch, ':', "{value}"),
                19 => assert_eq!(ch, '.', "{value}"),
                23 => assert_eq!(ch, 'Z', "{value}"),
                _ => assert!(ch.is_ascii_digit(), "non-digit in {value}"),
            }
        }
    }

    /// String order must equal chronological order.
    #[test]
    fn lexical_order_matches_chronological_order() {
        let first = rfc3339_from_millis(1_767_225_600_000).unwrap();
        let second = rfc3339_from_millis(1_767_225_600_001).unwrap();
        let third = rfc3339_from_millis(1_767_225_600_999).unwrap();
        let fourth = rfc3339_from_millis(1_767_225_601_000).unwrap();
        let mut sorted = vec![fourth.clone(), second.clone(), first.clone(), third.clone()];
        sorted.sort();
        assert_eq!(sorted, vec![first, second, third, fourth]);
    }

    /// Round trip through the same instant, and the pre-epoch clamp.
    #[test]
    fn system_time_conversion_is_stable() {
        let at = UNIX_EPOCH + std::time::Duration::from_millis(1_767_225_600_123);
        assert_eq!(
            rfc3339_from_system_time(at),
            rfc3339_from_millis(1_767_225_600_123).unwrap()
        );

        let before_epoch = UNIX_EPOCH - std::time::Duration::from_secs(1);
        assert_eq!(
            rfc3339_from_system_time(before_epoch),
            "1970-01-01T00:00:00.000Z"
        );
    }
}
