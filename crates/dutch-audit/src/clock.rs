//! Dependency-free UTC timestamp formatting.
//!
//! `chrono` is flagged as unmaintained by `RustSec` (`RUSTSEC-2026-0543`), so the
//! audit crate derives timestamps from `std::time::SystemTime` instead. Dates
//! are converted with the civil-from-days algorithm, which is valid for the
//! whole Unix epoch range used by audit logs.

use std::time::{SystemTime, UNIX_EPOCH};

/// Current UTC moment split into the parts needed by audit records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UtcTimestamp {
    /// Date in `YYYY-MM-DD` form (audit file name).
    pub date: String,
    /// RFC 3339 timestamp with millisecond precision.
    pub rfc3339: String,
}

/// Returns the current UTC timestamp.
#[must_use]
pub(crate) fn now_utc() -> UtcTimestamp {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let millis = duration.subsec_millis();
    format_utc(duration.as_secs(), millis)
}

/// Formats a Unix timestamp (seconds and extra milliseconds) as UTC.
#[must_use]
pub(crate) fn format_utc(secs: u64, millis: u32) -> UtcTimestamp {
    const SECONDS_PER_DAY: u64 = 86_400;

    let days = i64::try_from(secs / SECONDS_PER_DAY).unwrap_or(i64::MAX);
    let second_of_day = secs % SECONDS_PER_DAY;
    let (year, month, day) = civil_from_days(days);

    let date = format!("{year:04}-{month:02}-{day:02}");
    let rfc3339 = format!(
        "{date}T{:02}:{:02}:{:02}.{millis:03}Z",
        second_of_day / 3_600,
        (second_of_day % 3_600) / 60,
        second_of_day % 60,
    );

    UtcTimestamp { date, rfc3339 }
}

/// Converts days since the Unix epoch to a proleptic Gregorian date.
///
/// Implements Howard Hinnant's civil-from-days algorithm; `days` may be
/// negative for dates before 1970.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097; // [0, 146_096]
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365; // [0, 399]
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100); // [0, 365]
    let month_pointer = (5 * day_of_year + 2) / 153; // [0, 11]
    let day = u32::try_from(day_of_year - (153 * month_pointer + 2) / 5 + 1).unwrap_or(u32::MAX); // [1, 31]
    let month = u32::try_from(if month_pointer < 10 {
        month_pointer + 3
    } else {
        month_pointer - 9
    })
    .unwrap_or(u32::MAX); // [1, 12]

    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{civil_from_days, format_utc};

    #[test]
    fn format_epoch_is_1970_01_01() {
        let timestamp = format_utc(0, 0);
        assert_eq!(timestamp.date, "1970-01-01");
        assert_eq!(timestamp.rfc3339, "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn format_known_timestamp_with_milliseconds() {
        let timestamp = format_utc(1_700_000_000, 123);
        assert_eq!(timestamp.date, "2023-11-14");
        assert_eq!(timestamp.rfc3339, "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn format_one_billion_seconds() {
        let timestamp = format_utc(1_000_000_000, 0);
        assert_eq!(timestamp.rfc3339, "2001-09-09T01:46:40.000Z");
    }

    #[test]
    fn format_leap_day() {
        let timestamp = format_utc(951_782_400, 0);
        assert_eq!(timestamp.date, "2000-02-29");
    }

    #[test]
    fn format_end_of_year() {
        let timestamp = format_utc(1_735_689_599, 999);
        assert_eq!(timestamp.date, "2024-12-31");
        assert_eq!(timestamp.rfc3339, "2024-12-31T23:59:59.999Z");
    }

    #[test]
    fn civil_from_days_handles_negative_dates() {
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(-719_468), (0, 3, 1));
    }
}
