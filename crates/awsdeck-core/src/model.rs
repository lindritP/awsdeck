//! Small types shared by the backends and the TUI.

use jiff::Timestamp;

/// The profile and region a request runs with.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub profile: String,
    pub region: String,
}

impl Target {
    /// The same profile in another region, e.g. the one of an S3 bucket.
    pub fn in_region(&self, region: &str) -> Self {
        Self {
            profile: self.profile.clone(),
            region: region.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub at: Option<Timestamp>,
    pub text: String,
}

impl LogLine {
    /// A line of `docker logs --timestamps`: `2026-11-30T14:00:00.123456789Z message`.
    pub fn parse(line: &str) -> Self {
        if let Some((stamp, text)) = line.split_once(' ')
            && let Ok(at) = stamp.parse::<Timestamp>()
        {
            return Self {
                at: Some(at),
                text: text.to_owned(),
            };
        }
        Self {
            at: None,
            text: line.to_owned(),
        }
    }
}

/// What an action reports back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// Shown in the footer.
    pub message: String,
    /// Put into the clipboard, e.g. a presigned URL.
    pub clipboard: Option<String>,
}

impl Outcome {
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            clipboard: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_with_and_without_timestamp() {
        let line = LogLine::parse("2026-11-30T14:00:00.123456789Z Started Application in 4.2 s");
        assert_eq!(line.text, "Started Application in 4.2 s");
        assert_eq!(
            line.at.unwrap().to_string(),
            "2026-11-30T14:00:00.123456789Z"
        );
        assert_eq!(LogLine::parse("plain text").at, None);
    }
}
