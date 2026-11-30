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

/// Where log lines come from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LogSource {
    /// `docker logs` of a container on an instance, through SSM.
    Container { instance: String, container: String },
    /// A CloudWatch log group, or one of its streams.
    CloudWatch {
        group: String,
        stream: Option<String>,
    },
}

/// Where a shell goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Shell {
    /// Session Manager on an instance, running `command` if given.
    Instance { id: String, command: Option<String> },
    /// ECS Exec into a container of a task.
    Task {
        cluster: String,
        task: String,
        container: String,
    },
}

/// What an action reports back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// Shown in the footer.
    pub message: String,
    /// Put into the clipboard, e.g. a presigned URL.
    pub clipboard: Option<String>,
    /// Shown in a window, e.g. what a Lambda function returned: a title and the text.
    pub output: Option<(String, String)>,
}

impl Outcome {
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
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
