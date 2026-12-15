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
use jiff::civil::{Date, Weekday};
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;

/// Millisecond precision on purpose: see the module comment.
const PRINTER: DateTimePrinter = DateTimePrinter::new().precision(Some(3));

/// The current instant, as the stored timestamp format.
pub fn now_rfc3339() -> String {
    stamp(Timestamp::now())
}

/// Formats any instant in the stored UTC format.
pub fn rfc3339(timestamp: Timestamp) -> String {
    stamp(timestamp)
}

/// A local calendar day and the UTC instants that bound it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalDay {
    /// `YYYY-MM-DD` in the given zone.
    pub key: String,
    /// First instant of the day, in the stored UTC format (inclusive).
    pub start: String,
    /// First instant of the next day (exclusive).
    pub end: String,
}

/// The local Monday–Sunday week containing an instant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalWeek {
    /// `YYYY-MM-DD` of Monday.
    pub start_key: String,
    /// `YYYY-MM-DD` of Sunday.
    pub end_key: String,
    /// First instant of Monday, in the stored UTC format (inclusive).
    pub start: String,
    /// First instant of next Monday (exclusive).
    pub end: String,
    /// Local weekday of the instant the week was derived from.
    pub weekday: Weekday,
}

/// The local calendar day that contains `now`.
///
/// Stored timestamps are UTC, but "today" is a local-day question: at 08:00
/// local in +08:00 the UTC date is still the previous day, so truncating the
/// stored string would put the review a day behind. The conversion is explicit
/// through the zone so both sides of the boundary agree.
pub fn local_day(now: Timestamp, tz: &TimeZone) -> Option<LocalDay> {
    bounds(now.to_zoned_datetime(tz.clone()).date(), tz)
}

/// The local calendar week (Monday–Sunday) containing `now`.
pub fn local_week(now: Timestamp, tz: &TimeZone) -> Option<LocalWeek> {
    let date = now.to_zoned_datetime(tz.clone()).date();
    let offset = i64::from(date.weekday().to_monday_zero_offset());
    let monday = date.checked_sub(jiff::Span::new().days(offset)).ok()?;
    let sunday = monday.checked_add(jiff::Span::new().days(6)).ok()?;
    let next_monday = monday.checked_add(jiff::Span::new().days(7)).ok()?;
    let start = monday.to_zoned_datetime(tz.clone()).ok()?.timestamp();
    let end = next_monday.to_zoned_datetime(tz.clone()).ok()?.timestamp();
    Some(LocalWeek {
        start_key: monday.to_string(),
        end_key: sunday.to_string(),
        start: stamp(start),
        end: stamp(end),
        weekday: date.weekday(),
    })
}

fn bounds(date: Date, tz: &TimeZone) -> Option<LocalDay> {
    // `to_zoned_datetime` resolves midnight in the zone (a forward transition
    // may skip it), which is why the bounds are not computed as now ± 24h.
    let start = date.to_zoned_datetime(tz.clone()).ok()?.timestamp();
    let end = date
        .tomorrow()
        .ok()?
        .to_zoned_datetime(tz.clone())
        .ok()?
        .timestamp();
    Some(LocalDay {
        key: date.to_string(),
        start: stamp(start),
        end: stamp(end),
    })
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

    /// "Today" is a local-day question, not a UTC one.
    ///
    /// 2026-12-14T23:30:00Z is 07:30 on the 15th in +08:00. Truncating the
    /// stored string would call it the 14th and show yesterday's notes.
    #[test]
    fn local_day_uses_the_zone_boundary() {
        let tz = jiff::tz::offset(8).to_time_zone();
        let now = "2026-12-14T23:30:00Z".parse::<Timestamp>().unwrap();
        let day = local_day(now, &tz).unwrap();
        assert_eq!(day.key, "2026-12-15");
        assert_eq!(day.start, "2026-12-14T16:00:00.000Z");
        assert_eq!(day.end, "2026-12-15T16:00:00.000Z");
    }

    /// A UTC-negative zone sees the opposite offset: 01:00Z is still the 14th.
    #[test]
    fn local_day_handles_negative_offsets() {
        let tz = jiff::tz::offset(-5).to_time_zone();
        let now = "2026-12-15T01:00:00Z".parse::<Timestamp>().unwrap();
        let day = local_day(now, &tz).unwrap();
        assert_eq!(day.key, "2026-12-14");
        assert_eq!(day.start, "2026-12-14T05:00:00.000Z");
        assert_eq!(day.end, "2026-12-15T05:00:00.000Z");
    }

    #[test]
    fn local_week_spans_monday_to_sunday_in_the_local_zone() {
        let tz = jiff::tz::offset(8).to_time_zone();
        // Tuesday 2026-12-15 12:00 +08:00.
        let now = "2026-12-15T04:00:00Z".parse::<Timestamp>().unwrap();
        let week = local_week(now, &tz).unwrap();
        assert_eq!(week.start_key, "2026-12-14");
        assert_eq!(week.end_key, "2026-12-20");
        assert_eq!(week.weekday, Weekday::Tuesday);
        // Monday 00:00 local (+08:00) is Sunday 16:00 UTC.
        assert_eq!(week.start, "2026-12-13T16:00:00.000Z");
        assert_eq!(week.end, "2026-12-20T16:00:00.000Z");
    }

    #[test]
    fn local_week_handles_sunday_as_the_last_day() {
        let tz = jiff::tz::offset(8).to_time_zone();
        let now = "2026-12-20T04:00:00Z".parse::<Timestamp>().unwrap();
        let week = local_week(now, &tz).unwrap();
        assert_eq!(week.start_key, "2026-12-14");
        assert_eq!(week.end_key, "2026-12-20");
        assert_eq!(week.weekday, Weekday::Sunday);
    }
}
