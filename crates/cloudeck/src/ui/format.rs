//! Times as lists and logs show them.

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

/// `14:10:36`
pub fn clock(at: Timestamp, time_zone: &TimeZone) -> String {
    at.to_zoned_datetime(time_zone.clone())
        .strftime("%H:%M:%S")
        .to_string()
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
    fn clock_in_the_time_zone() {
        let at: Timestamp = "2027-01-11T13:36:52Z".parse().unwrap();
        assert_eq!(clock(at, &TimeZone::UTC), "13:36:52");
    }
}
