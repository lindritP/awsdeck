//! The action log: one JSON line per action that changed or tried to change something in AWS.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// RFC 3339, UTC
    pub time: String,
    pub profile: String,
    pub account: Option<String>,
    pub region: String,
    /// e.g. `redeploy`
    pub action: String,
    /// e.g. the instance ID or the bucket and key
    pub target: String,
    /// `ok`, or `failed: <reason>`
    pub outcome: String,
}

impl Entry {
    pub fn now(
        profile: &str,
        account: Option<&str>,
        region: &str,
        action: &str,
        target: &str,
    ) -> Self {
        Self {
            time: jiff::Timestamp::now().to_string(),
            profile: profile.to_owned(),
            account: account.map(ToOwned::to_owned),
            region: region.to_owned(),
            action: action.to_owned(),
            target: target.to_owned(),
            outcome: String::new(),
        }
    }

    pub fn succeeded(mut self) -> Self {
        self.outcome = "ok".into();
        self
    }

    /// `ok: <detail>`, e.g. the ID of the started command.
    pub fn succeeded_with(mut self, detail: &str) -> Self {
        self.outcome = format!("ok: {detail}");
        self
    }

    pub fn failed(mut self, reason: &str) -> Self {
        self.outcome = format!("failed: {reason}");
        self
    }
}

#[derive(Debug, Clone)]
pub struct ActionLog {
    path: PathBuf,
}

impl ActionLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// `~/.local/state/cloudeck/actions.log`
    pub fn default_path() -> Option<PathBuf> {
        crate::paths::state_dir().map(|dir| dir.join("actions.log"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&self, entry: &Entry) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        // account IDs and resource names are nobody else's business
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut line = serde_json::to_string(entry).map_err(io::Error::other)?;
        line.push('\n');
        options.open(&self.path)?.write_all(line.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_one_json_line_per_entry() {
        let dir = tempfile::tempdir().unwrap();
        let log = ActionLog::new(dir.path().join("nested/actions.log"));
        let entry = Entry::now(
            "prod",
            Some("111122223333"),
            "eu-central-1",
            "redeploy",
            "i-0abc",
        );
        log.record(&entry.clone().succeeded()).unwrap();
        log.record(&entry.failed("timeout")).unwrap();

        let text = fs::read_to_string(log.path()).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["action"], "redeploy");
        assert_eq!(lines[0]["account"], "111122223333");
        assert_eq!(lines[0]["outcome"], "ok");
        assert_eq!(lines[1]["outcome"], "failed: timeout");
        assert!(lines[0]["time"].as_str().unwrap().ends_with('Z'));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = ActionLog::new(dir.path().join("actions.log"));
        log.record(&Entry::now("p", None, "r", "a", "t").succeeded())
            .unwrap();
        let mode = fs::metadata(log.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
