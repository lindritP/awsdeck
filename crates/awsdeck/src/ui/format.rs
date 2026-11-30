//! Times, durations and sizes as the dashboard shows them.

use jiff::{Timestamp, tz::TimeZone};

/// `just now`, `12 min ago`, `5 h ago`, `3 days ago`.
pub fn ago(then: Timestamp, now: Timestamp) -> String {
    let seconds = now.duration_since(then).as_secs();
    match seconds {
        ..45 => "just now".into(),
        45..5400 => format!("{} min ago", (seconds + 30) / 60),
        5400..172_800 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// An uptime: `12 min`, `5 h`, `47 days`.
pub fn duration(seconds: u64) -> String {
    match seconds {
        ..3600 => format!("{} min", seconds / 60),
        3600..172_800 => format!("{} h", seconds / 3600),
        _ => format!("{} days", seconds / 86_400),
    }
}

/// Decimal units as the AWS console shows them: `389 KB`, `2.4 MB`.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = count as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `11 Jan 2027`
pub fn date(at: Timestamp, time_zone: &TimeZone) -> String {
    at.to_zoned_datetime(time_zone.clone())
        .strftime("%-d %b %Y")
        .to_string()
}

/// `14:10:36`
pub fn clock(at: Timestamp, time_zone: &TimeZone) -> String {
    at.to_zoned_datetime(time_zone.clone())
        .strftime("%H:%M:%S")
        .to_string()
}

/// Whole days from `now` until `then`, negative if past.
pub fn days_until(then: Timestamp, now: Timestamp) -> i64 {
    then.duration_since(now).as_hours().div_euclid(24)
}

pub fn percent(part: u64, whole: u64) -> u64 {
    part.saturating_mul(100).checked_div(whole).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;

    fn now() -> Timestamp {
        "2026-11-30T12:00:00Z".parse().unwrap()
    }

    fn before(seconds: i64) -> Timestamp {
        now() - SignedDuration::from_secs(seconds)
    }

    #[test]
    fn ages() {
        assert_eq!(ago(before(-5), now()), "just now");
        assert_eq!(ago(before(10), now()), "just now");
        assert_eq!(ago(before(50), now()), "1 min ago");
        assert_eq!(ago(before(89 * 60), now()), "89 min ago");
        assert_eq!(ago(before(5 * 3600), now()), "5 h ago");
        assert_eq!(ago(before(47 * 3600), now()), "47 h ago");
        assert_eq!(ago(before(3 * 86_400), now()), "3 days ago");
    }

    #[test]
    fn uptimes() {
        assert_eq!(duration(600), "10 min");
        assert_eq!(duration(5 * 3600), "5 h");
        assert_eq!(duration(47 * 86_400 + 5), "47 days");
    }

    #[test]
    fn sizes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(389_445), "389 KB");
        assert_eq!(bytes(2_431_118), "2.4 MB");
        assert_eq!(bytes(32_133_591_040), "32.1 GB");
    }

    #[test]
    fn dates_and_days() {
        let at: Timestamp = "2027-01-11T13:36:52Z".parse().unwrap();
        assert_eq!(date(at, &TimeZone::UTC), "11 Jan 2027");
        assert_eq!(clock(at, &TimeZone::UTC), "13:36:52");
        assert_eq!(days_until(at, now()), 42);
        assert_eq!(days_until(before(3600), now()), -1);
    }
}
