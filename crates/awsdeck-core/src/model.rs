//! What the dashboard shows, independent of where it comes from (AWS or the demo).

use std::net::IpAddr;

use jiff::Timestamp;

/// The profile and region a request runs with.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub profile: String,
    pub region: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub instance_id: String,
    pub name: Option<String>,
    /// `running`, `stopped`, …
    pub state: String,
    pub instance_type: String,
    pub public_ip: Option<String>,
    pub launched_at: Option<Timestamp>,
    /// Session Manager: `Online`, `ConnectionLost`, …; `None` if the agent never registered.
    pub ssm_ping: Option<String>,
}

impl Server {
    pub fn is_running(&self) -> bool {
        self.state == "running"
    }

    pub fn ssm_online(&self) -> bool {
        self.ssm_ping.as_deref() == Some("Online")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

impl Usage {
    pub fn percent_used(&self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        // what df shows: used of what is usable (reserved blocks are neither)
        let usable = (self.used + self.available).max(1);
        (self.used.saturating_mul(100) / usable).min(100) as u8
    }
}

/// What the status script found on the server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Host {
    pub uptime_secs: Option<u64>,
    /// The 1, 5 and 15 minute load averages, as the kernel prints them.
    pub load: Option<String>,
    pub memory: Option<Usage>,
    pub disk: Option<Usage>,
    /// `None` if the server cannot tell (no dnf).
    pub reboot_required: Option<bool>,
    pub containers: Vec<Container>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    /// Compose service name, e.g. `backend`.
    pub service: Option<String>,
    pub project: Option<String>,
    pub image: String,
    /// `running`, `exited`, `restarting`, …
    pub state: String,
    /// What `docker ps` shows, e.g. `Up 2 days (healthy)`.
    pub status: String,
    /// `healthy`, `unhealthy` or `starting`, if the container has a health check.
    pub health: Option<String>,
    pub cpu: Option<String>,
    pub memory: Option<String>,
}

impl Container {
    pub fn label(&self) -> &str {
        self.service.as_deref().unwrap_or(&self.name)
    }

    /// The tag of the image, e.g. `06a9078b` of `….amazonaws.com/invoice-backend:06a9078b`.
    pub fn image_tag(&self) -> Option<&str> {
        let last = self.image.rsplit('/').next()?;
        last.split_once(':').map(|(_, tag)| tag)
    }

    /// The repository name, e.g. `invoice-backend`.
    pub fn image_repository(&self) -> &str {
        let last = self.image.rsplit('/').next().unwrap_or(&self.image);
        last.split_once(':')
            .map_or(last, |(repository, _)| repository)
    }

    pub fn is_ok(&self) -> bool {
        self.state == "running" && self.health.as_deref() != Some("unhealthy")
    }
}

/// An image tag that can be deployed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// The newest push of the tag over all repositories.
    pub pushed_at: Timestamp,
    /// In how many of the project's repositories the tag exists.
    pub repositories: usize,
    /// Whether it exists in all of them, so it can be deployed.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deployment {
    pub command_id: String,
    pub requested_at: Timestamp,
    /// SSM's status: `Success`, `Failed`, `InProgress`, …
    pub status: String,
    pub release: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub key: String,
    pub last_modified: Timestamp,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupJob {
    /// `COMPLETED`, `FAILED`, `RUNNING`, …
    pub state: String,
    pub created_at: Timestamp,
    pub completed_at: Option<Timestamp>,
    pub resource_type: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    pub status: Option<u16>,
    pub elapsed_ms: u64,
    /// Whether the body contains the expected text; `None` if nothing is expected.
    pub body_ok: Option<bool>,
    pub certificate_expires: Option<Timestamp>,
    /// What the URL's host resolves to.
    pub addresses: Vec<IpAddr>,
    /// The request failed before there was a status.
    pub error: Option<String>,
}

impl Health {
    pub fn is_ok(&self) -> bool {
        self.error.is_none()
            && self
                .status
                .is_some_and(|status| (200..400).contains(&status))
            && self.body_ok != Some(false)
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

/// The state of a command that runs on the server through SSM, e.g. a deployment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRun {
    pub status: String,
    pub output: String,
    pub finished: bool,
}

impl CommandRun {
    pub fn succeeded(&self) -> bool {
        self.status == "Success"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container(image: &str) -> Container {
        Container {
            name: "web-1".into(),
            service: None,
            project: None,
            image: image.into(),
            state: "running".into(),
            status: "Up".into(),
            health: None,
            cpu: None,
            memory: None,
        }
    }

    #[test]
    fn image_tag_and_repository() {
        let ecr =
            container("111122223333.dkr.ecr.eu-central-1.amazonaws.com/invoice-backend:06a9078b");
        assert_eq!(ecr.image_tag(), Some("06a9078b"));
        assert_eq!(ecr.image_repository(), "invoice-backend");
        let with_port = container("registry:5000/team/app");
        assert_eq!(with_port.image_tag(), None);
        assert_eq!(with_port.image_repository(), "app");
        assert_eq!(container("postgres:18.6").image_tag(), Some("18.6"));
    }

    #[test]
    fn disk_usage_as_df_shows_it() {
        let usage = Usage {
            total: 100,
            used: 45,
            available: 45,
        };
        assert_eq!(usage.percent_used(), 50);
    }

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

    #[test]
    fn health_needs_a_good_status_and_the_expected_body() {
        let ok = Health {
            status: Some(200),
            body_ok: Some(true),
            ..Health::default()
        };
        assert!(ok.is_ok());
        assert!(
            !Health {
                status: Some(503),
                ..ok.clone()
            }
            .is_ok()
        );
        assert!(
            !Health {
                body_ok: Some(false),
                ..ok.clone()
            }
            .is_ok()
        );
        assert!(!Health::default().is_ok());
    }
}
