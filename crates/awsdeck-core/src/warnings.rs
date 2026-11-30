//! What deserves attention on the dashboard, worked out from what the dashboard knows.

use std::net::IpAddr;

use jiff::{SignedDuration, Timestamp};

use crate::{
    model::{BackupJob, Deployment, Health, Host, Release, Server, StoredObject},
    project::Project,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Should be looked at soon.
    Warning,
    /// Something is broken.
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub level: Level,
    pub text: String,
}

/// Everything known so far; `None` where nothing has arrived yet.
#[derive(Debug, Default)]
pub struct Facts<'a> {
    pub server: Option<&'a Server>,
    pub host: Option<&'a Host>,
    pub health: Option<&'a Health>,
    pub releases: Option<&'a [Release]>,
    pub deployments: Option<&'a [Deployment]>,
    /// `Some(None)`: the backups were listed and there are none.
    pub s3_backup: Option<Option<&'a StoredObject>>,
    pub backup_jobs: Option<&'a [BackupJob]>,
}

const DISK_PERCENT: u8 = 85;
const CERTIFICATE_DAYS: i64 = 14;
/// Daily snapshots, plus the time AWS Backup may take to start and finish them.
const SNAPSHOT_HOURS: i64 = 30;

pub fn warnings(project: &Project, facts: &Facts, now: Timestamp) -> Vec<Warning> {
    let mut warnings = Vec::new();
    let mut add = |level, text: String| warnings.push(Warning { level, text });

    if let Some(server) = facts.server {
        if !server.is_running() {
            add(
                Level::Danger,
                format!("server {} is {}", server.instance_id, server.state),
            );
        } else if !server.ssm_online() {
            add(
                Level::Danger,
                format!(
                    "Session Manager cannot reach the server ({})",
                    server.ssm_ping.as_deref().unwrap_or("agent not registered")
                ),
            );
        }
    }

    if let Some(host) = facts.host {
        if let Some(disk) = host.disk
            && disk.percent_used() >= DISK_PERCENT
        {
            add(
                Level::Warning,
                format!("disk {} % full", disk.percent_used()),
            );
        }
        if host.reboot_required == Some(true) {
            add(
                Level::Warning,
                "reboot required: updates (e.g. a new kernel) wait for it".into(),
            );
        }
        for container in host.containers.iter().filter(|c| !c.is_ok()) {
            add(
                Level::Danger,
                format!("container {}: {}", container.label(), container.status),
            );
        }
        if host.containers.is_empty() && project.server.is_some() {
            add(Level::Warning, "no containers on the server".into());
        }
    }

    if let (Some(health), Some(config)) = (facts.health, &project.health) {
        if let Some(error) = &health.error {
            add(Level::Danger, format!("health check failed: {error}"));
        } else if let Some(status) = health.status.filter(|s| !(200..400).contains(s)) {
            add(Level::Danger, format!("health check: HTTP {status}"));
        } else if health.body_ok == Some(false) {
            add(
                Level::Danger,
                format!(
                    "health check: the response does not contain {:?}",
                    config.expect.as_deref().unwrap_or_default()
                ),
            );
        }
        if let Some(expires) = health.certificate_expires {
            let days = expires.duration_since(now).as_hours() / 24;
            if days < CERTIFICATE_DAYS {
                add(
                    Level::Danger,
                    format!("TLS certificate expires in {days} days"),
                );
            }
        }
        if config.check_dns
            && let Some(ip) = facts.server.and_then(|s| s.public_ip.as_deref())
            && health.error.is_none()
            && !health
                .addresses
                .iter()
                .any(|address| ip.parse::<IpAddr>().is_ok_and(|ip| ip == *address))
        {
            let found = health
                .addresses
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            add(
                Level::Danger,
                format!("DNS points to {found}, not to the server ({ip})"),
            );
        }
    }

    if let (Some(deployments), Some(host)) = (facts.deployments, facts.host)
        && let Some(last) = deployments.first()
        && last.status != "Success"
        && last.status != "InProgress"
        && last.status != "Pending"
    {
        let running = running_release(host).unwrap_or("?");
        add(
            Level::Danger,
            format!(
                "the last deployment ({}) ended with {}; running: {running}",
                last.release.as_deref().unwrap_or("?"),
                last.status
            ),
        );
    }

    if let (Some(s3), Some(config)) = (facts.s3_backup, &project.backups.s3) {
        match s3 {
            None => add(
                Level::Danger,
                format!(
                    "no database backup in s3://{}/{}",
                    config.bucket, config.prefix
                ),
            ),
            Some(object) => {
                let hours = now.duration_since(object.last_modified).as_hours();
                if hours > i64::from(config.max_age_hours) {
                    add(
                        Level::Danger,
                        format!("newest database backup is {hours} hours old"),
                    );
                }
            }
        }
    }

    if let (Some(jobs), Some(vault)) = (facts.backup_jobs, &project.backups.aws_backup_vault) {
        let newest = jobs.iter().max_by_key(|job| job.created_at);
        match newest {
            None => add(
                Level::Danger,
                format!("no AWS Backup job in vault {vault} in the last days"),
            ),
            Some(job)
                if job.state == "FAILED" || job.state == "ABORTED" || job.state == "EXPIRED" =>
            {
                add(
                    Level::Danger,
                    format!("last snapshot job {}", job.state.to_lowercase()),
                );
            }
            Some(job)
                if now.duration_since(job.created_at)
                    > SignedDuration::from_hours(SNAPSHOT_HOURS) =>
            {
                let hours = now.duration_since(job.created_at).as_hours();
                add(
                    Level::Warning,
                    format!("last snapshot job started {hours} hours ago"),
                );
            }
            Some(_) => {}
        }
    }

    warnings.sort_by_key(|warning| std::cmp::Reverse(warning.level));
    warnings
}

/// The release the server runs: the tag of the first container that has one from the project's repositories.
pub fn running_release(host: &Host) -> Option<&str> {
    host.containers
        .iter()
        .filter(|c| c.image.contains(".amazonaws.com/"))
        .find_map(|c| c.image_tag())
}

/// Releases newer than the running one, if the running one is known.
pub fn newer_releases<'a>(releases: &'a [Release], running: &str) -> Vec<&'a Release> {
    let Some(current) = releases.iter().find(|r| r.tag == running) else {
        return Vec::new();
    };
    releases
        .iter()
        .filter(|r| r.complete && r.pushed_at > current.pushed_at)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Container, Usage};

    fn project() -> Project {
        toml::from_str(
            r#"
            [project]
            name = "x"
            [server]
            instance = "tag:Name=x"
            [health]
            url = "https://app.example.com/health"
            expect = "UP"
            check_dns = true
            [backups]
            s3 = { bucket = "b", prefix = "backups/" }
            aws_backup_vault = "v"
            "#,
        )
        .unwrap()
    }

    fn now() -> Timestamp {
        "2026-11-30T12:00:00Z".parse().unwrap()
    }

    fn hours_ago(hours: i64) -> Timestamp {
        now() - SignedDuration::from_hours(hours)
    }

    fn server() -> Server {
        Server {
            instance_id: "i-1".into(),
            name: None,
            state: "running".into(),
            instance_type: "t4g.small".into(),
            public_ip: Some("203.0.113.10".into()),
            launched_at: None,
            ssm_ping: Some("Online".into()),
        }
    }

    fn container(name: &str, status: &str) -> Container {
        Container {
            name: name.into(),
            service: Some(name.into()),
            project: None,
            image: format!("111122223333.dkr.ecr.eu-central-1.amazonaws.com/{name}:abc123"),
            state: "running".into(),
            status: status.into(),
            health: status
                .contains("(unhealthy)")
                .then(|| "unhealthy".to_owned()),
            cpu: None,
            memory: None,
        }
    }

    fn healthy_host() -> Host {
        Host {
            disk: Some(Usage {
                total: 100,
                used: 40,
                available: 60,
            }),
            reboot_required: Some(false),
            containers: vec![container("backend", "Up 1 day (healthy)")],
            ..Host::default()
        }
    }

    fn good_health() -> Health {
        Health {
            status: Some(200),
            body_ok: Some(true),
            certificate_expires: Some(hours_ago(-24 * 60)),
            addresses: vec!["203.0.113.10".parse().unwrap()],
            ..Health::default()
        }
    }

    fn backup(hours: i64) -> StoredObject {
        StoredObject {
            key: "backups/x.dump".into(),
            last_modified: hours_ago(hours),
            size: 1,
        }
    }

    fn job(state: &str, hours: i64) -> BackupJob {
        BackupJob {
            state: state.into(),
            created_at: hours_ago(hours),
            completed_at: None,
            resource_type: Some("EC2".into()),
        }
    }

    fn texts(warnings: Vec<Warning>) -> Vec<String> {
        warnings.into_iter().map(|w| w.text).collect()
    }

    #[test]
    fn all_good_means_no_warnings() {
        let (server, host, health, s3, jobs) = (
            server(),
            healthy_host(),
            good_health(),
            backup(10),
            [job("COMPLETED", 8)],
        );
        let facts = Facts {
            server: Some(&server),
            host: Some(&host),
            health: Some(&health),
            s3_backup: Some(Some(&s3)),
            backup_jobs: Some(&jobs),
            ..Facts::default()
        };
        assert_eq!(warnings(&project(), &facts, now()), []);
    }

    #[test]
    fn nothing_known_means_no_warnings() {
        assert_eq!(warnings(&project(), &Facts::default(), now()), []);
    }

    #[test]
    fn server_problems() {
        let stopped = Server {
            state: "stopped".into(),
            ..server()
        };
        let facts = Facts {
            server: Some(&stopped),
            ..Facts::default()
        };
        assert_eq!(
            texts(warnings(&project(), &facts, now())),
            ["server i-1 is stopped"]
        );

        let lost = Server {
            ssm_ping: Some("ConnectionLost".into()),
            ..server()
        };
        let facts = Facts {
            server: Some(&lost),
            ..Facts::default()
        };
        assert_eq!(
            texts(warnings(&project(), &facts, now())),
            ["Session Manager cannot reach the server (ConnectionLost)"]
        );
    }

    #[test]
    fn host_problems_dangers_first() {
        let host = Host {
            disk: Some(Usage {
                total: 100,
                used: 90,
                available: 10,
            }),
            reboot_required: Some(true),
            containers: vec![container("postgres", "Up 1 day (unhealthy)")],
            ..Host::default()
        };
        let facts = Facts {
            host: Some(&host),
            ..Facts::default()
        };
        assert_eq!(
            texts(warnings(&project(), &facts, now())),
            [
                "container postgres: Up 1 day (unhealthy)",
                "disk 90 % full",
                "reboot required: updates (e.g. a new kernel) wait for it"
            ]
        );
    }

    #[test]
    fn health_problems() {
        let server = server();
        let check = |health: Health| {
            let facts = Facts {
                server: Some(&server),
                health: Some(&health),
                ..Facts::default()
            };
            texts(warnings(&project(), &facts, now()))
        };
        assert_eq!(
            check(Health {
                status: Some(502),
                ..good_health()
            }),
            ["health check: HTTP 502"]
        );
        assert_eq!(
            check(Health {
                body_ok: Some(false),
                ..good_health()
            }),
            ["health check: the response does not contain \"UP\""]
        );
        assert_eq!(
            check(Health {
                certificate_expires: Some(hours_ago(-24 * 5)),
                ..good_health()
            }),
            ["TLS certificate expires in 5 days"]
        );
        assert_eq!(
            check(Health {
                addresses: vec!["1.2.3.4".parse().unwrap()],
                ..good_health()
            }),
            ["DNS points to 1.2.3.4, not to the server (203.0.113.10)"]
        );
        assert_eq!(
            check(Health {
                error: Some("timeout".into()),
                status: None,
                addresses: vec![],
                ..good_health()
            }),
            ["health check failed: timeout"]
        );
    }

    #[test]
    fn backup_problems() {
        let check = |s3: Option<&StoredObject>, jobs: &[BackupJob]| {
            let facts = Facts {
                s3_backup: Some(s3),
                backup_jobs: Some(jobs),
                ..Facts::default()
            };
            texts(warnings(&project(), &facts, now()))
        };
        assert_eq!(
            check(Some(&backup(30)), &[job("COMPLETED", 8)]),
            ["newest database backup is 30 hours old"]
        );
        assert_eq!(
            check(None, &[job("COMPLETED", 8)]),
            ["no database backup in s3://b/backups/"]
        );
        assert_eq!(
            check(Some(&backup(1)), &[]),
            ["no AWS Backup job in vault v in the last days"]
        );
        assert_eq!(
            check(Some(&backup(1)), &[job("COMPLETED", 32), job("FAILED", 8)]),
            ["last snapshot job failed"]
        );
        assert_eq!(
            check(Some(&backup(1)), &[job("COMPLETED", 40)]),
            ["last snapshot job started 40 hours ago"]
        );
    }

    #[test]
    fn failed_deployment() {
        let host = healthy_host();
        let deployments = [Deployment {
            command_id: "c".into(),
            requested_at: hours_ago(1),
            status: "Failed".into(),
            release: Some("def456".into()),
            comment: None,
        }];
        let facts = Facts {
            host: Some(&host),
            deployments: Some(&deployments),
            ..Facts::default()
        };
        assert_eq!(
            texts(warnings(&project(), &facts, now())),
            ["the last deployment (def456) ended with Failed; running: abc123"]
        );
    }

    #[test]
    fn newer_releases_than_the_running_one() {
        let release = |tag: &str, hours, complete| Release {
            tag: tag.into(),
            pushed_at: hours_ago(hours),
            repositories: 2,
            complete,
        };
        let releases = [
            release("new", 1, true),
            release("half", 2, false),
            release("run", 5, true),
            release("old", 9, true),
        ];
        let newer: Vec<&str> = newer_releases(&releases, "run")
            .iter()
            .map(|r| r.tag.as_str())
            .collect();
        assert_eq!(newer, ["new"]);
        assert!(newer_releases(&releases, "unknown").is_empty());
    }
}
