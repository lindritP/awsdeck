//! One module per AWS service: SDK calls turned into items, details and actions.

pub mod backup;
pub mod cloudfront;
pub mod costs;
pub mod dynamodb;
pub mod ec2;
pub mod ecr;
pub mod ecs;
pub mod eks;
pub mod elb;
pub mod iam;
pub mod lambda;
pub mod logs;
pub mod rds;
pub mod route53;
pub mod s3;
pub mod secrets;
pub mod sns;
pub mod sqs;
pub mod ssm;
pub mod tags;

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

/// `30 seconds`, `4 days`: in the largest unit that divides it.
pub(crate) fn duration(seconds: i64) -> String {
    let (value, unit) = match seconds {
        0 => return "none".into(),
        s if s % 86_400 == 0 => (s / 86_400, "day"),
        s if s % 3_600 == 0 => (s / 3_600, "hour"),
        s if s % 60 == 0 => (s / 60, "minute"),
        s => (s, "second"),
    };
    format!("{value} {unit}{}", if value == 1 { "" } else { "s" })
}

/// Standard base64, as Lambda returns its log tail.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let text = text.trim().trim_end_matches('=');
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        buffer = buffer << 6 | u32::from(value(c)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
        }
    }
    Some(bytes)
}

/// Undoes the percent-encoding of IAM policy documents.
pub fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = |at: usize| {
            bytes
                .get(at)
                .and_then(|b| char::from(*b).to_digit(16))
                .map(|d| d as u8)
        };
        match (bytes[index], hex(index + 1), hex(index + 2)) {
            (b'%', Some(high), Some(low)) => {
                decoded.push(high << 4 | low);
                index += 3;
            }
            (b'+', ..) => {
                decoded.push(b' ');
                index += 1;
            }
            (byte, ..) => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// JSON indented for reading; other text as it is.
pub fn pretty_json(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .and_then(|value| serde_json::to_string_pretty(&value))
        .unwrap_or_else(|_| text.to_owned())
}

/// Details made of what the list shows, for things AWS has no more about.
pub fn cell_details(
    kind: crate::resource::Kind,
    item: &crate::resource::Item,
) -> crate::resource::Details {
    let info = crate::catalog::info(kind);
    let fields = info
        .columns
        .iter()
        .zip(&item.cells)
        .map(|(column, cell)| {
            let value = match &cell.sort {
                crate::resource::SortValue::Time(at) => {
                    at.strftime("%Y-%m-%d %H:%M UTC").to_string()
                }
                _ => cell.text.clone(),
            };
            (label(column.title), value)
        })
        .filter(|(_, value)| !value.is_empty())
        .collect();
    crate::resource::Details {
        sections: vec![crate::resource::Section {
            title: crate::catalog::singular(info.title),
            fields,
        }],
    }
}

/// A column title as a label: `PUBLIC IP` → `Public IP`, an empty one → `Status`.
pub(crate) fn label(title: &str) -> String {
    const ACRONYMS: [&str; 9] = ["ID", "ARN", "IP", "TTL", "URI", "CPU", "VPC", "KMS", "SSO"];
    if title.is_empty() {
        return "Status".into();
    }
    title
        .split(' ')
        .enumerate()
        .map(|(index, word)| {
            if ACRONYMS.contains(&word) {
                word.to_owned()
            } else if index == 0 {
                let lower = word.to_lowercase();
                let mut chars = lower.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect())
                    .unwrap_or_default()
            } else {
                word.to_lowercase()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `f` for every one of `values` at the same time, the results in the same order: lists that need a request per
/// row (queue attributes, cluster details) take as long as the slowest one, not the sum.
pub(crate) async fn each<T, F, Fut>(values: Vec<T>, f: F) -> Vec<Fut::Output>
where
    F: Fn(T) -> Fut,
    Fut: std::future::Future + Send + 'static,
    Fut::Output: Send + 'static,
{
    let count = values.len();
    let mut tasks = tokio::task::JoinSet::new();
    for (index, value) in values.into_iter().enumerate() {
        let future = f(value);
        tasks.spawn(async move { (index, future.await) });
    }
    let mut results: Vec<Option<Fut::Output>> = (0..count).map(|_| None).collect();
    while let Some(joined) = tasks.join_next().await {
        if let Ok((index, result)) = joined {
            results[index] = Some(result);
        }
    }
    results.into_iter().flatten().collect()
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
    fn base64() {
        assert_eq!(base64_decode("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
        assert_eq!(base64_decode("Zm9v").unwrap(), b"foo");
        assert_eq!(base64_decode("Zg==").unwrap(), b"f");
        assert_eq!(base64_decode("no!"), None);
    }

    #[test]
    fn policy_documents_are_decoded() {
        assert_eq!(
            url_decode("%7B%22Version%22%3A%222012-10-17%22%7D"),
            r#"{"Version":"2012-10-17"}"#
        );
        assert_eq!(url_decode("100%"), "100%");
        assert_eq!(pretty_json("{\"a\":1}"), "{\n  \"a\": 1\n}");
        assert_eq!(pretty_json("not json"), "not json");
    }

    #[test]
    fn labels_keep_acronyms() {
        assert_eq!(label("PUBLIC IP"), "Public IP");
        assert_eq!(label("ARN"), "ARN");
        assert_eq!(label("LAST USED"), "Last used");
        assert_eq!(label(""), "Status");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(30), "30 seconds");
        assert_eq!(duration(345_600), "4 days");
        assert_eq!(duration(3_600), "1 hour");
        assert_eq!(duration(0), "none");
    }

    #[test]
    fn sizes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(389_445), "389 KB");
        assert_eq!(bytes(2_431_118), "2.4 MB");
        assert_eq!(bytes(32_133_591_040), "32.1 GB");
    }
}
