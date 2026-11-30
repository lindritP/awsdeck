//! One module per AWS service: SDK calls turned into items, details and actions.

pub mod ec2;
pub mod s3;

use aws_smithy_types::DateTime;
use jiff::Timestamp;

use crate::backend::BackendError;

pub(crate) fn timestamp(time: &DateTime) -> Timestamp {
    Timestamp::new(time.secs(), time.subsec_nanos() as i32).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// `2026-11-28 09:38 UTC`, for details.
pub(crate) fn when(time: Option<&DateTime>) -> String {
    time.map(|time| timestamp(time).strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default()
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

pub(crate) fn input<'a>(
    inputs: &'a [String],
    index: usize,
    label: &str,
) -> Result<&'a str, BackendError> {
    inputs
        .get(index)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| BackendError::Other(format!("{label} is missing")))
}

pub(crate) fn tags_section<'a>(
    tags: impl Iterator<Item = (Option<&'a str>, Option<&'a str>)>,
) -> crate::resource::Section {
    let mut tags: Vec<(String, String)> = tags
        .map(|(key, value)| {
            (
                key.unwrap_or_default().to_owned(),
                value.unwrap_or_default().to_owned(),
            )
        })
        .collect();
    tags.sort();
    crate::resource::Section {
        title: "Tags".into(),
        fields: tags,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(389_445), "389 KB");
        assert_eq!(bytes(2_431_118), "2.4 MB");
        assert_eq!(bytes(32_133_591_040), "32.1 GB");
    }
}
