use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};

use super::{Backend, BackendError, Handover, Identity};
use crate::{
    model::{
        BackupJob, CommandRun, Container, Deployment, Health, Host, LogLine, Release, Server,
        StoredObject, Target, Usage,
    },
    profiles::{Profile, ProfileKind},
    project::{Deploy, InstanceSelector, Project},
};

/// The project of the demo, as if read from `.awsdeck.toml`.
pub const DEMO_PROJECT: &str = r#"
[project]
name = "Acme Shop"
profile = "acme-prod"
region = "eu-central-1"

[server]
instance = "tag:Name=acme-shop"
compose_project = "acme-shop"
run_as = "ec2-user"

[deploy]
ssm_document = "acme-shop-deploy"
parameter = "ReleaseId"
ecr_repositories = ["shop-api", "shop-web"]

[health]
url = "https://shop.example.com/api/health"
expect = "UP"
check_dns = true

[backups]
s3 = { bucket = "acme-shop-data", prefix = "backups/db/daily/" }
aws_backup_vault = "acme-shop"
"#;

const INSTANCE: &str = "i-0d3m0a1b2c3d4e5f6";
const SERVER_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
/// Releases, newest first, with their age in hours. The server runs the second one.
const RELEASES: [(&str, i64); 5] = [
    ("b7d3e015", 3),
    ("4f2a9c1e", 50),
    ("91c0ffee", 122),
    ("0a1b2c3d", 220),
    ("5e6f7a8b", 400),
];
/// How many polls a demo deployment stays in progress.
const DEPLOY_POLLS: u32 = 3;

#[derive(Debug)]
struct State {
    /// `acme-staging` starts logged out, to show the login.
    logged_in: HashSet<String>,
    running: String,
    deploying: HashMap<String, (String, u32)>,
    deployments: Vec<Deployment>,
}

/// Made-up profiles, accounts and a project for `--demo`: no AWS account needed.
#[derive(Debug)]
pub struct DemoBackend {
    state: Mutex<State>,
    latency: Duration,
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new(Duration::from_millis(450))
    }
}

fn ago(hours: i64) -> Timestamp {
    Timestamp::now() - SignedDuration::from_hours(hours)
}

impl DemoBackend {
    pub const FIRST_PROFILE: &str = "acme-prod";
    /// Protected in demo mode, so the demo shows the badge.
    pub const PROTECTED: &str = "*prod*";

    pub fn new(latency: Duration) -> Self {
        let deployments = RELEASES[1..]
            .iter()
            .enumerate()
            .map(|(index, (tag, hours))| Deployment {
                command_id: format!("demo-{index}"),
                requested_at: ago(*hours - 1),
                status: "Success".into(),
                release: Some((*tag).into()),
                comment: Some(format!("pipeline {}", 4711 - index)),
            })
            .collect();
        Self {
            state: Mutex::new(State {
                logged_in: HashSet::from(["acme-prod".to_owned()]),
                running: RELEASES[1].0.into(),
                deploying: HashMap::new(),
                deployments,
            }),
            latency,
        }
    }

    pub fn project() -> Project {
        toml::from_str(DEMO_PROJECT).expect("the demo project is valid")
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn wait(&self, factor: u32) {
        tokio::time::sleep(self.latency * factor).await;
    }
}

fn container(service: &str, image: &str, status: &str, cpu: &str, memory: &str) -> Container {
    Container {
        name: format!("acme-shop-{service}-1"),
        service: Some(service.into()),
        project: Some("acme-shop".into()),
        image: image.into(),
        state: "running".into(),
        status: status.into(),
        health: ["healthy", "unhealthy"]
            .into_iter()
            .find(|word| status.contains(&format!("({word})")))
            .map(Into::into),
        cpu: Some(cpu.into()),
        memory: Some(memory.into()),
    }
}

fn log_text(container: &str, index: u64) -> String {
    let paths = [
        "/api/orders",
        "/api/cart",
        "/api/products?page=2",
        "/api/health",
        "/api/checkout",
    ];
    let path = paths[(index % paths.len() as u64) as usize];
    let millis = 7 + (index * 37) % 180;
    match container {
        "acme-shop-caddy-1" => format!(
            r#"{{"level":"info","msg":"handled request","request":{{"method":"GET","uri":"{path}"}},"status":200,"duration":0.0{millis}}}"#
        ),
        "acme-shop-postgres-1" => format!(
            "LOG:  checkpoint complete: wrote {} buffers",
            10 + index % 90
        ),
        "acme-shop-worker-1" => format!(
            "INFO  job SendOrderMail#{} done in {millis} ms",
            9000 + index
        ),
        _ => format!("INFO  GET {path} -> 200 ({millis} ms)"),
    }
}

#[async_trait]
impl Backend for DemoBackend {
    fn profiles(&self) -> Vec<Profile> {
        let profile = |name: &str, kind, region: &str| Profile {
            name: name.into(),
            kind,
            region: Some(region.into()),
        };
        vec![
            profile("acme-prod", ProfileKind::Sso, "eu-central-1"),
            profile("acme-staging", ProfileKind::Sso, "eu-central-1"),
            profile("sandbox", ProfileKind::Static, "us-east-1"),
        ]
    }

    async fn identity(&self, profile: &str, _region: &str) -> Result<Identity, BackendError> {
        self.wait(1).await;
        let logged_in = self.state().logged_in.contains(profile);
        let (account, arn) = match profile {
            "acme-prod" | "acme-staging" if !logged_in => return Err(BackendError::LoginRequired),
            "acme-prod" => (
                "111122223333",
                "arn:aws:sts::111122223333:assumed-role/AWSReservedSSO_AdministratorAccess_0f1e2d3c4b5a6978/demo",
            ),
            "acme-staging" => (
                "444455556666",
                "arn:aws:sts::444455556666:assumed-role/AWSReservedSSO_PowerUserAccess_8a7b6c5d4e3f2a1b/demo",
            ),
            "sandbox" => ("777788889999", "arn:aws:iam::777788889999:user/demo"),
            _ => {
                return Err(BackendError::NoCredentials(format!(
                    "the demo has no profile {profile}"
                )));
            }
        };
        Ok(Identity {
            account: account.into(),
            arn: arn.into(),
        })
    }

    fn login(&self, profile: &str) -> Handover {
        self.state().logged_in.insert(profile.to_owned());
        Handover::Done
    }

    fn forget_credentials(&self, _profile: &str) {}

    async fn server(
        &self,
        target: &Target,
        selector: &InstanceSelector,
    ) -> Result<Server, BackendError> {
        self.wait(1).await;
        if target.profile != "acme-prod" {
            return Err(BackendError::Other(format!(
                "no instance matches {selector}"
            )));
        }
        Ok(Server {
            instance_id: INSTANCE.into(),
            name: Some("acme-shop".into()),
            state: "running".into(),
            instance_type: "t4g.small".into(),
            public_ip: Some(SERVER_IP.to_string()),
            launched_at: Some(ago(24 * 47)),
            ssm_ping: Some("Online".into()),
        })
    }

    async fn host(
        &self,
        _target: &Target,
        _instance_id: &str,
        _compose_project: Option<&str>,
    ) -> Result<Host, BackendError> {
        self.wait(3).await;
        let running = self.state().running.clone();
        let registry = "111122223333.dkr.ecr.eu-central-1.amazonaws.com";
        let api = format!("{registry}/shop-api:{running}");
        let web = format!("{registry}/shop-web:{running}");
        Ok(Host {
            uptime_secs: Some(9 * 86_400 + 4 * 3600),
            load: Some("0.21 0.18 0.15".into()),
            memory: Some(Usage {
                total: 1_983_512_576,
                used: 1_180_000_000,
                available: 640_000_000,
            }),
            disk: Some(Usage {
                total: 32_196_526_080,
                used: 13_421_772_800,
                available: 18_774_753_280,
            }),
            reboot_required: Some(true),
            containers: vec![
                container("api", &api, "Up 2 days (healthy)", "1.24%", "412.6MiB"),
                container(
                    "caddy",
                    "caddy:2.11.7-alpine",
                    "Up 9 days",
                    "0.03%",
                    "21.4MiB",
                ),
                container(
                    "postgres",
                    "postgres:18.6",
                    "Up 9 days (healthy)",
                    "0.41%",
                    "96.2MiB",
                ),
                container("web", &web, "Up 2 days", "0.00%", "6.8MiB"),
                container("worker", &api, "Up 2 days", "0.12%", "188.0MiB"),
            ],
        })
    }

    async fn releases(
        &self,
        _target: &Target,
        deploy: &Deploy,
    ) -> Result<Vec<Release>, BackendError> {
        self.wait(1).await;
        Ok(RELEASES
            .iter()
            .map(|(tag, hours)| Release {
                tag: (*tag).into(),
                pushed_at: ago(*hours),
                repositories: deploy.ecr_repositories.len(),
                complete: true,
            })
            .collect())
    }

    async fn deployments(
        &self,
        _target: &Target,
        _deploy: &Deploy,
    ) -> Result<Vec<Deployment>, BackendError> {
        self.wait(1).await;
        Ok(self.state().deployments.clone())
    }

    async fn newest_object(
        &self,
        _target: &Target,
        _bucket: &str,
        prefix: &str,
    ) -> Result<Option<StoredObject>, BackendError> {
        self.wait(1).await;
        let at = ago(7);
        Ok(Some(StoredObject {
            key: format!("{prefix}shop-{}.dump", at.strftime("%Y-%m-%dT%H%M%SZ")),
            last_modified: at,
            size: 2_431_118,
        }))
    }

    async fn backup_jobs(
        &self,
        _target: &Target,
        _vault: &str,
    ) -> Result<Vec<BackupJob>, BackendError> {
        self.wait(1).await;
        Ok([6, 30, 54]
            .map(|hours| BackupJob {
                state: "COMPLETED".into(),
                created_at: ago(hours),
                completed_at: Some(ago(hours - 2)),
                resource_type: Some("EC2".into()),
            })
            .into())
    }

    async fn health(&self, _url: &str, expect: Option<&str>) -> Health {
        self.wait(1).await;
        Health {
            status: Some(200),
            elapsed_ms: 87,
            body_ok: expect.map(|_| true),
            certificate_expires: Some(ago(-24 * 52)),
            addresses: vec![IpAddr::V4(SERVER_IP)],
            error: None,
        }
    }

    async fn logs(
        &self,
        _target: &Target,
        _instance_id: &str,
        container: &str,
        since: Option<Timestamp>,
    ) -> Result<Vec<LogLine>, BackendError> {
        self.wait(2).await;
        let now = Timestamp::now();
        let seconds = now.as_second().unsigned_abs();
        let line = |at: Timestamp, index: u64| LogLine {
            at: Some(at),
            text: log_text(container, index),
        };
        Ok(match since {
            None => (0..80)
                .rev()
                .map(|n| {
                    line(
                        now - SignedDuration::from_secs(n * 41 + 3),
                        seconds - n as u64,
                    )
                })
                .collect(),
            // one or two new lines per poll
            Some(_) => (0..=seconds % 2).map(|n| line(now, seconds + n)).collect(),
        })
    }

    async fn start_deploy(
        &self,
        _target: &Target,
        _instance_id: &str,
        _deploy: &Deploy,
        release: &str,
    ) -> Result<String, BackendError> {
        self.wait(1).await;
        let mut state = self.state();
        let command_id = format!("demo-deploy-{}", state.deploying.len() + 1);
        state
            .deploying
            .insert(command_id.clone(), (release.to_owned(), 0));
        state.deployments.insert(
            0,
            Deployment {
                command_id: command_id.clone(),
                requested_at: Timestamp::now(),
                status: "InProgress".into(),
                release: Some(release.to_owned()),
                comment: Some("awsdeck redeploy".into()),
            },
        );
        Ok(command_id)
    }

    async fn command_run(
        &self,
        _target: &Target,
        command_id: &str,
        _instance_id: &str,
    ) -> Result<CommandRun, BackendError> {
        self.wait(1).await;
        let mut state = self.state();
        let Some((release, polls)) = state.deploying.get_mut(command_id) else {
            return Err(BackendError::Other(format!("no command {command_id}")));
        };
        *polls += 1;
        let (release, polls) = (release.clone(), *polls);
        let steps = [
            "settings from /acme-shop/prod: 9 parameters, no changes".to_owned(),
            format!("pulling images for release {release}"),
            "Container acme-shop-api-1  Recreated".to_owned(),
            "Container acme-shop-api-1  Healthy".to_owned(),
            format!("release {release} is running"),
        ];
        let shown = (polls as usize + 1).min(steps.len());
        let finished = polls > DEPLOY_POLLS;
        if finished {
            state.running = release;
            if let Some(deployment) = state
                .deployments
                .iter_mut()
                .find(|d| d.command_id == command_id)
            {
                deployment.status = "Success".into();
            }
        }
        Ok(CommandRun {
            status: if finished { "Success" } else { "InProgress" }.into(),
            output: steps[..shown].join("\n") + "\n",
            finished,
        })
    }

    fn shell(&self, _target: &Target, _instance_id: &str, _command: Option<&str>) -> Handover {
        Handover::Unsupported("the demo has no server to open a shell on".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            profile: "acme-prod".into(),
            region: "eu-central-1".into(),
        }
    }

    #[tokio::test]
    async fn staging_needs_a_login_first() {
        let demo = DemoBackend::new(Duration::ZERO);
        assert_eq!(
            demo.identity("acme-staging", "eu-central-1").await,
            Err(BackendError::LoginRequired)
        );
        assert_eq!(demo.login("acme-staging"), Handover::Done);
        let identity = demo.identity("acme-staging", "eu-central-1").await.unwrap();
        assert_eq!(identity.account, "444455556666");
    }

    #[tokio::test]
    async fn every_profile_has_an_account() {
        let demo = DemoBackend::new(Duration::ZERO);
        for profile in demo.profiles() {
            demo.login(&profile.name);
            assert!(
                demo.identity(&profile.name, "eu-central-1").await.is_ok(),
                "{}",
                profile.name
            );
        }
    }

    #[test]
    fn the_demo_project_is_valid() {
        let project = DemoBackend::project();
        assert_eq!(
            project.project.profile.as_deref(),
            Some(DemoBackend::FIRST_PROFILE)
        );
    }

    #[tokio::test]
    async fn a_deployment_finishes_and_changes_the_running_release() {
        let demo = DemoBackend::new(Duration::ZERO);
        let deploy = DemoBackend::project().deploy.unwrap();
        let id = demo
            .start_deploy(&target(), INSTANCE, &deploy, "b7d3e015")
            .await
            .unwrap();
        let mut run = demo.command_run(&target(), &id, INSTANCE).await.unwrap();
        while !run.finished {
            run = demo.command_run(&target(), &id, INSTANCE).await.unwrap();
        }
        assert!(run.succeeded());
        assert!(run.output.contains("release b7d3e015 is running"));
        let host = demo.host(&target(), INSTANCE, None).await.unwrap();
        assert_eq!(crate::warnings::running_release(&host), Some("b7d3e015"));
        let deployments = demo.deployments(&target(), &deploy).await.unwrap();
        assert_eq!(deployments[0].status, "Success");
    }

    #[tokio::test]
    async fn logs_continue_after_the_newest_line() {
        let demo = DemoBackend::new(Duration::ZERO);
        let first = demo
            .logs(&target(), INSTANCE, "acme-shop-api-1", None)
            .await
            .unwrap();
        assert_eq!(first.len(), 80);
        let more = demo
            .logs(
                &target(),
                INSTANCE,
                "acme-shop-api-1",
                first.last().unwrap().at,
            )
            .await
            .unwrap();
        assert!(!more.is_empty() && more.len() <= 2);
    }
}
