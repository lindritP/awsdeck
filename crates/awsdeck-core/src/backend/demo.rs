use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};

use super::{Backend, BackendError, Handover, Identity, aws::container_item};
use crate::{
    catalog,
    host::Container,
    model::{LogLine, Outcome, Target},
    profiles::{Profile, ProfileKind},
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
    services::bytes,
};

struct Instance {
    id: &'static str,
    name: &'static str,
    kind: &'static str,
    zone: &'static str,
    public_ip: &'static str,
    private_ip: &'static str,
    launched_hours: i64,
    groups: &'static [&'static str],
}

const INSTANCES: [Instance; 4] = [
    Instance {
        id: "i-0a1b2c3d4e5f60001",
        name: "shop-web-1",
        kind: "t4g.small",
        zone: "eu-central-1a",
        public_ip: "203.0.113.10",
        private_ip: "172.31.14.15",
        launched_hours: 24 * 47,
        groups: &["sg-0web00000000001", "sg-0ssm00000000003"],
    },
    Instance {
        id: "i-0a1b2c3d4e5f60002",
        name: "shop-web-2",
        kind: "t4g.small",
        zone: "eu-central-1b",
        public_ip: "203.0.113.11",
        private_ip: "172.31.22.40",
        launched_hours: 24 * 47,
        groups: &["sg-0web00000000001", "sg-0ssm00000000003"],
    },
    Instance {
        id: "i-0a1b2c3d4e5f60003",
        name: "shop-worker",
        kind: "t4g.medium",
        zone: "eu-central-1a",
        public_ip: "",
        private_ip: "172.31.9.201",
        launched_hours: 24 * 12,
        groups: &["sg-0ssm00000000003"],
    },
    Instance {
        id: "i-0a1b2c3d4e5f60004",
        name: "bastion",
        kind: "t4g.nano",
        zone: "eu-central-1c",
        public_ip: "203.0.113.42",
        private_ip: "172.31.40.7",
        launched_hours: 24 * 160,
        groups: &["sg-0ssh00000000002"],
    },
];

/// Security groups: ID, name, description, rules (direction, protocol, ports, peer, description).
type Rule = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);
const GROUPS: [(&str, &str, &str, &[Rule]); 3] = [
    (
        "sg-0web00000000001",
        "shop-web",
        "HTTP and HTTPS from everywhere",
        &[
            ("in", "tcp", "80", "0.0.0.0/0", "HTTP"),
            ("in", "tcp", "443", "0.0.0.0/0", "HTTPS"),
            ("in", "udp", "443", "0.0.0.0/0", "HTTP/3"),
            ("out", "all", "all", "0.0.0.0/0", ""),
        ],
    ),
    (
        "sg-0ssh00000000002",
        "bastion-ssh",
        "SSH from the office",
        &[
            ("in", "tcp", "22", "198.51.100.0/24", "office"),
            ("out", "all", "all", "0.0.0.0/0", ""),
        ],
    ),
    (
        "sg-0ssm00000000003",
        "ssm-only",
        "No inbound traffic, Session Manager only",
        &[("out", "tcp", "443", "0.0.0.0/0", "SSM and ECR")],
    ),
];

const BUCKETS: [(&str, &str, i64); 3] = [
    ("acme-shop-assets", "eu-central-1", 24 * 400),
    ("acme-shop-backups", "eu-central-1", 24 * 400),
    ("acme-logs-archive", "us-east-1", 24 * 900),
];

#[derive(Debug)]
struct State {
    /// `acme-staging` starts logged out, to show the login.
    logged_in: HashSet<String>,
    /// Instance states that differ from `running`.
    states: HashMap<String, String>,
}

/// Made-up profiles, accounts and resources for `--demo`: no AWS account needed.
#[derive(Debug)]
pub struct DemoBackend {
    state: Mutex<State>,
    latency: Duration,
    /// A fixed "now" for tests; the real clock otherwise.
    clock: Option<Timestamp>,
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new(Duration::from_millis(350))
    }
}

impl DemoBackend {
    pub const FIRST_PROFILE: &str = "acme-prod";
    /// Protected in demo mode, so the demo shows the badge.
    pub const PROTECTED: &str = "*prod*";

    pub fn new(latency: Duration) -> Self {
        Self {
            state: Mutex::new(State {
                logged_in: HashSet::from(["acme-prod".to_owned()]),
                states: HashMap::from([("i-0a1b2c3d4e5f60003".to_owned(), "stopped".to_owned())]),
            }),
            latency,
            clock: None,
        }
    }

    /// No waiting and a fixed clock: the same data every time, for tests.
    pub fn fixed(now: Timestamp) -> Self {
        Self {
            clock: Some(now),
            ..Self::new(Duration::ZERO)
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> Timestamp {
        self.clock.unwrap_or_else(Timestamp::now)
    }

    fn ago(&self, hours: i64) -> Timestamp {
        self.now() - SignedDuration::from_hours(hours)
    }

    async fn wait(&self) {
        tokio::time::sleep(self.latency).await;
    }

    fn instance_state(&self, id: &str) -> String {
        self.state()
            .states
            .get(id)
            .cloned()
            .unwrap_or_else(|| "running".into())
    }

    fn instances(&self) -> Vec<Item> {
        INSTANCES
            .iter()
            .map(|instance| {
                let state = self.instance_state(instance.id);
                let running = state == "running";
                let tone = match state.as_str() {
                    "running" => Tone::Good,
                    "stopped" | "terminated" => Tone::Muted,
                    _ => Tone::Warn,
                };
                Item::new(
                    instance.id,
                    instance.name,
                    vec![
                        Cell::text(instance.name),
                        Cell::muted(instance.id),
                        Cell::text(&state).tone(tone),
                        Cell::text(instance.kind),
                        Cell::muted(instance.zone),
                        Cell::text(if running { instance.public_ip } else { "" }),
                        Cell::muted(instance.private_ip),
                        Cell::time(Some(self.ago(instance.launched_hours))),
                    ],
                )
                .state(state)
                .opens(
                    Kind::Ec2SecurityGroups,
                    Scope::SecurityGroups(
                        instance.groups.iter().map(|g| (*g).to_owned()).collect(),
                    ),
                )
            })
            .collect()
    }

    fn volumes(&self) -> Vec<Item> {
        let mut items: Vec<Item> = INSTANCES
            .iter()
            .enumerate()
            .map(|(index, instance)| {
                let id = format!("vol-0d3m0{index:012}");
                let size = if instance.name == "shop-worker" {
                    50
                } else {
                    30
                };
                Item::new(
                    &id,
                    format!("{}-root", instance.name),
                    vec![
                        Cell::text(format!("{}-root", instance.name)),
                        Cell::muted(&id),
                        Cell::number(format!("{size} GiB"), size),
                        Cell::text("gp3"),
                        Cell::text("in-use").tone(Tone::Good),
                        Cell::text(instance.id),
                        Cell::muted(instance.zone),
                        Cell::time(Some(self.ago(instance.launched_hours))),
                    ],
                )
                .state("in-use")
            })
            .collect();
        items.push(
            Item::new(
                "vol-0d3m0000000000099",
                "old-data",
                vec![
                    Cell::text("old-data"),
                    Cell::muted("vol-0d3m0000000000099"),
                    Cell::number("100 GiB", 100),
                    Cell::text("gp2"),
                    Cell::text("available").tone(Tone::Good),
                    Cell::empty(),
                    Cell::muted("eu-central-1a"),
                    Cell::time(Some(self.ago(24 * 700))),
                ],
            )
            .state("available"),
        );
        items
    }

    fn addresses(&self) -> Vec<Item> {
        vec![
            Item::new(
                "eipalloc-0d3m0000000000001",
                "shop-web-1",
                vec![
                    Cell::text("shop-web-1"),
                    Cell::text("203.0.113.10"),
                    Cell::muted("eipalloc-0d3m0000000000001"),
                    Cell::text(INSTANCES[0].id),
                    Cell::muted(INSTANCES[0].private_ip),
                ],
            )
            .state("associated"),
            Item::new(
                "eipalloc-0d3m0000000000002",
                "198.51.100.200",
                vec![
                    Cell::empty(),
                    Cell::text("198.51.100.200"),
                    Cell::muted("eipalloc-0d3m0000000000002"),
                    Cell::empty(),
                    Cell::empty(),
                ],
            )
            .state("free"),
        ]
    }

    fn groups(&self, ids: Option<&[String]>) -> Vec<Item> {
        GROUPS
            .iter()
            .filter(|(id, ..)| ids.is_none_or(|ids| ids.iter().any(|wanted| wanted == id)))
            .map(|(id, name, description, rules)| {
                let inbound = rules.iter().filter(|rule| rule.0 == "in").count() as i64;
                let outbound = rules.len() as i64 - inbound;
                Item::new(
                    *id,
                    *name,
                    vec![
                        Cell::text(*name),
                        Cell::muted(*id),
                        Cell::muted("vpc-0d3m00000000001"),
                        Cell::number(inbound.to_string(), inbound),
                        Cell::number(outbound.to_string(), outbound),
                        Cell::muted(*description),
                    ],
                )
                .opens(
                    Kind::Ec2SecurityGroupRules,
                    Scope::SecurityGroup((*id).to_owned()),
                )
            })
            .collect()
    }

    fn rules(&self, group: &str) -> Vec<Item> {
        let Some((_, _, _, rules)) = GROUPS.iter().find(|(id, ..)| *id == group) else {
            return Vec::new();
        };
        rules
            .iter()
            .enumerate()
            .map(|(index, (direction, protocol, ports, peer, description))| {
                let id = format!("sgr-{}{index}", &group[3..15]);
                let egress = *direction == "out";
                let open = !egress && *peer == "0.0.0.0/0";
                Item::new(
                    &id,
                    format!("{direction} {protocol} {ports} {peer}"),
                    vec![
                        Cell::text(if egress { "outbound" } else { "inbound" }),
                        Cell::text(*protocol),
                        Cell::text(*ports),
                        Cell::text(*peer).tone(if open { Tone::Warn } else { Tone::Normal }),
                        Cell::muted(*description),
                        Cell::muted(&id),
                    ],
                )
                .state(if egress { "egress" } else { "ingress" })
            })
            .collect()
    }

    fn containers(&self, instance: &str) -> Result<Vec<Item>, BackendError> {
        if self.instance_state(instance) != "running" {
            return Err(BackendError::Other("the instance is not running".into()));
        }
        if instance == "i-0a1b2c3d4e5f60004" {
            return Err(BackendError::Other(
                "Docker is not installed on this instance".into(),
            ));
        }
        let services: &[(&str, &str, &str, &str, &str)] = if instance == "i-0a1b2c3d4e5f60003" {
            &[(
                "worker",
                "shop-worker:4f2a9c1e",
                "Up 12 days",
                "2.10%",
                "388MiB",
            )]
        } else {
            &[
                (
                    "api",
                    "shop-api:4f2a9c1e",
                    "Up 2 days (healthy)",
                    "1.24%",
                    "412.6MiB",
                ),
                (
                    "caddy",
                    "caddy:2.11.7-alpine",
                    "Up 9 days",
                    "0.03%",
                    "21.4MiB",
                ),
                (
                    "postgres",
                    "postgres:18.6",
                    "Up 9 days (healthy)",
                    "0.41%",
                    "96.2MiB",
                ),
                ("web", "shop-web:4f2a9c1e", "Up 2 days", "0.00%", "6.8MiB"),
            ]
        };
        Ok(services
            .iter()
            .map(|(service, image, status, cpu, memory)| {
                let name = format!("shop-{service}-1");
                container_item(Container {
                    raw: serde_json::json!({ "Names": name, "Image": image, "Status": status, "State": "running" })
                        .to_string(),
                    name,
                    service: Some((*service).to_owned()),
                    project: Some("shop".into()),
                    image: format!("111122223333.dkr.ecr.eu-central-1.amazonaws.com/{image}"),
                    state: "running".into(),
                    status: (*status).to_owned(),
                    health: status.contains("(healthy)").then(|| "healthy".to_owned()),
                    cpu: Some((*cpu).to_owned()),
                    memory: Some((*memory).to_owned()),
                })
            })
            .collect())
    }

    fn buckets(&self) -> Vec<Item> {
        BUCKETS
            .iter()
            .map(|(name, region, hours)| {
                Item::new(
                    *name,
                    *name,
                    vec![
                        Cell::text(*name),
                        Cell::muted(*region),
                        Cell::time(Some(self.ago(*hours))),
                    ],
                )
                .opens(
                    Kind::S3Objects,
                    Scope::Folder {
                        bucket: (*name).to_owned(),
                        region: (*region).to_owned(),
                        prefix: String::new(),
                    },
                )
            })
            .collect()
    }

    fn objects(&self, bucket: &str, region: &str, prefix: &str) -> Vec<Item> {
        let (folders, files): (&[&str], &[(&str, i64, i64)]) = match (bucket, prefix) {
            ("acme-shop-assets", "") => (
                &["images/", "invoices/"],
                &[("index.html", 4_812, 30), ("robots.txt", 68, 2000)],
            ),
            ("acme-shop-assets", "images/") => (
                &[],
                &[("logo.svg", 12_388, 800), ("hero.webp", 381_204, 90)],
            ),
            ("acme-shop-assets", "invoices/") => (
                &["invoices/2025/"],
                &[
                    ("INV-1001.pdf", 84_211, 50),
                    ("INV-1002.pdf", 91_870, 26),
                    ("INV-1003.pdf", 77_302, 3),
                ],
            ),
            ("acme-shop-backups", "") => (&["db/"], &[]),
            ("acme-shop-backups", "db/") => (
                &[],
                &[
                    ("shop-2026-11-28.dump", 2_388_120, 55),
                    ("shop-2026-11-29.dump", 2_401_552, 31),
                    ("shop-2026-11-30.dump", 2_431_118, 7),
                ],
            ),
            _ => (&[], &[]),
        };
        let folder_items = folders.iter().map(|folder| {
            let key = if folder.starts_with(prefix) {
                (*folder).to_owned()
            } else {
                format!("{prefix}{folder}")
            };
            let name = format!(
                "{}/",
                key.trim_end_matches('/').rsplit('/').next().unwrap_or(&key)
            );
            Item::new(
                &key,
                &name,
                vec![
                    Cell::text(&name).tone(Tone::Accent),
                    Cell::empty(),
                    Cell::empty(),
                    Cell::empty(),
                ],
            )
            .opens(
                Kind::S3Objects,
                Scope::Folder {
                    bucket: bucket.to_owned(),
                    region: region.to_owned(),
                    prefix: key.clone(),
                },
            )
        });
        let file_items = files.iter().map(|(name, size, hours)| {
            let key = format!("{prefix}{name}");
            Item::new(
                &key,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::number(bytes(*size as u64), *size),
                    Cell::muted("STANDARD"),
                    Cell::time(Some(self.ago(*hours))),
                ],
            )
            .opens(
                Kind::S3Versions,
                Scope::Object {
                    bucket: bucket.to_owned(),
                    region: region.to_owned(),
                    key: key.clone(),
                },
            )
        });
        folder_items.chain(file_items).collect()
    }

    fn versions(&self, key: &str) -> Vec<Item> {
        let name = key.rsplit('/').next().unwrap_or(key);
        [
            (3, 4_812, "latest"),
            (30, 4_790, "older"),
            (240, 4_455, "older"),
        ]
        .iter()
        .enumerate()
        .map(|(index, (hours, size, state))| {
            let id = format!("3HL4kqtJlcpXroDTDmJ{index}rDqBvmBDnlZx");
            let latest = *state == "latest";
            Item::new(
                &id,
                name,
                vec![
                    Cell::text(&id),
                    if latest {
                        Cell::text("latest").tone(Tone::Good)
                    } else {
                        Cell::empty()
                    },
                    Cell::number(bytes(*size as u64), *size),
                    Cell::time(Some(self.ago(*hours))),
                    Cell::muted("STANDARD"),
                ],
            )
            .state(*state)
        })
        .collect()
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
        self.wait().await;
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

    async fn list(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        _token: Option<String>,
    ) -> Result<Page, BackendError> {
        self.wait().await;
        // the other demo accounts are empty
        if target.profile != Self::FIRST_PROFILE {
            return Ok(Page::default());
        }
        let items = match (kind, scope) {
            (Kind::Ec2Instances, _) => self.instances(),
            (Kind::Ec2Volumes, _) => self.volumes(),
            (Kind::Ec2Addresses, _) => self.addresses(),
            (Kind::Ec2SecurityGroups, Scope::SecurityGroups(ids)) => self.groups(Some(ids)),
            (Kind::Ec2SecurityGroups, _) => self.groups(None),
            (Kind::Ec2SecurityGroupRules, Scope::SecurityGroup(group)) => self.rules(group),
            (Kind::Ec2Containers, Scope::Instance(instance)) => {
                self.wait().await;
                self.containers(instance)?
            }
            (Kind::S3Buckets, _) => self.buckets(),
            (
                Kind::S3Objects,
                Scope::Folder {
                    bucket,
                    region,
                    prefix,
                },
            ) => self.objects(bucket, region, prefix),
            (Kind::S3Versions, Scope::Object { key, .. }) => self.versions(key),
            _ => {
                return Err(BackendError::Other(format!(
                    "the demo has no {kind:?} here"
                )));
            }
        };
        Ok(Page { items, next: None })
    }

    async fn describe(
        &self,
        _target: &Target,
        kind: Kind,
        _scope: &Scope,
        item: &Item,
    ) -> Result<Details, BackendError> {
        self.wait().await;
        let info = catalog::info(kind);
        let fields = info
            .columns
            .iter()
            .zip(&item.cells)
            .map(|(column, cell)| {
                let label = if column.title.is_empty() {
                    "Status"
                } else {
                    column.title
                };
                let mut label = label.to_lowercase();
                label[..1].make_ascii_uppercase();
                (label, cell.text.clone())
            })
            .filter(|(_, value)| !value.is_empty())
            .collect();
        let mut sections = vec![Section {
            title: info.title.trim_end_matches('s').to_owned(),
            fields,
        }];
        if matches!(kind, Kind::Ec2Instances | Kind::S3Buckets) {
            sections.push(Section {
                title: "Tags".into(),
                fields: vec![
                    ("Name".into(), item.name.clone()),
                    ("Project".into(), "acme-shop".into()),
                ],
            });
        }
        Ok(Details { sections })
    }

    async fn raw(
        &self,
        _target: &Target,
        kind: Kind,
        _scope: &Scope,
        item: &Item,
    ) -> Result<String, BackendError> {
        self.wait().await;
        if let Some(raw) = &item.raw {
            let value: serde_json::Value = serde_json::from_str(raw)
                .map_err(|error| BackendError::Other(error.to_string()))?;
            return serde_json::to_string_pretty(&value)
                .map_err(|error| BackendError::Other(error.to_string()));
        }
        let object: serde_json::Map<String, serde_json::Value> = catalog::info(kind)
            .columns
            .iter()
            .zip(&item.cells)
            .filter(|(column, cell)| !column.title.is_empty() && !cell.text.is_empty())
            .map(|(column, cell)| {
                let key: String = column
                    .title
                    .split(' ')
                    .map(|word| {
                        let mut word = word.to_lowercase();
                        word[..1].make_ascii_uppercase();
                        word
                    })
                    .collect();
                (key, serde_json::Value::String(cell.text.clone()))
            })
            .collect();
        serde_json::to_string_pretty(&object)
            .map_err(|error| BackendError::Other(error.to_string()))
    }

    async fn act(
        &self,
        _target: &Target,
        kind: Kind,
        scope: &Scope,
        item: &Item,
        action: Action,
        inputs: &[String],
    ) -> Result<Outcome, BackendError> {
        self.wait().await;
        let set_state = |state: &str| {
            self.state()
                .states
                .insert(item.id.clone(), state.to_owned());
        };
        Ok(match (kind, action) {
            (Kind::Ec2Instances, Action::Start) => {
                set_state("running");
                Outcome::message(format!("Starting {}", item.name))
            }
            (Kind::Ec2Instances, Action::Stop) => {
                set_state("stopped");
                Outcome::message(format!("Stopping {}", item.name))
            }
            (Kind::Ec2Instances, Action::Terminate) => {
                set_state("terminated");
                Outcome::message(format!("Terminating {}", item.name))
            }
            (_, Action::PresignedUrl) => {
                let bucket = match scope {
                    Scope::Folder { bucket, .. } | Scope::Object { bucket, .. } => bucket.as_str(),
                    _ => "bucket",
                };
                Outcome {
                    message: format!("Presigned URL for {} copied (demo)", item.name),
                    clipboard: Some(format!(
                        "https://{bucket}.s3.eu-central-1.amazonaws.com/{}?X-Amz-Signature=demo",
                        item.id
                    )),
                }
            }
            (_, Action::Download) => Outcome::message(format!(
                "Demo: {} would be saved as {}",
                item.name,
                inputs.first().map(String::as_str).unwrap_or_default()
            )),
            (_, action) => Outcome::message(format!("Demo: {action:?} done for {}", item.name)),
        })
    }

    async fn logs(
        &self,
        _target: &Target,
        _instance_id: &str,
        container: &str,
        since: Option<Timestamp>,
    ) -> Result<Vec<LogLine>, BackendError> {
        self.wait().await;
        let now = self.now();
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
            // one or two new lines per read
            Some(_) => (0..=seconds % 2).map(|n| line(now, seconds + n)).collect(),
        })
    }

    fn shell(&self, _target: &Target, _instance_id: &str, _command: Option<&str>) -> Handover {
        Handover::Unsupported("the demo has no instance to open a shell on".into())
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
        "shop-caddy-1" => {
            format!(r#"{{"level":"info","msg":"handled request","uri":"{path}","status":200}}"#)
        }
        "shop-postgres-1" => format!(
            "LOG:  checkpoint complete: wrote {} buffers",
            10 + index % 90
        ),
        "shop-worker-1" => format!(
            "INFO  job SendOrderMail#{} done in {millis} ms",
            9000 + index
        ),
        _ => format!("INFO  GET {path} -> 200 ({millis} ms)"),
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

    fn demo() -> DemoBackend {
        DemoBackend::fixed("2026-11-30T12:00:00Z".parse().unwrap())
    }

    #[tokio::test]
    async fn staging_needs_a_login_first() {
        let demo = demo();
        assert_eq!(
            demo.identity("acme-staging", "eu-central-1").await,
            Err(BackendError::LoginRequired)
        );
        assert_eq!(demo.login("acme-staging"), Handover::Done);
        assert_eq!(
            demo.identity("acme-staging", "eu-central-1")
                .await
                .unwrap()
                .account,
            "444455556666"
        );
    }

    #[tokio::test]
    async fn every_list_of_the_catalogue_has_items_and_matching_columns() {
        let demo = demo();
        for info in catalog::top_level() {
            let page = demo
                .list(&target(), info.kind, &Scope::Region, None)
                .await
                .unwrap();
            assert!(!page.items.is_empty(), "{:?}", info.kind);
            for item in &page.items {
                assert_eq!(
                    item.cells.len(),
                    info.columns.len(),
                    "{:?} {}",
                    info.kind,
                    item.id
                );
            }
        }
    }

    #[tokio::test]
    async fn drill_down_reaches_every_level() {
        let demo = demo();
        let mut scope = Scope::Region;
        let mut kind = Kind::S3Buckets;
        let mut seen = vec![kind];
        // bucket → folder → file → versions
        for _ in 0..3 {
            let page = demo.list(&target(), kind, &scope, None).await.unwrap();
            let next = page
                .items
                .iter()
                .find_map(|item| item.open.clone())
                .unwrap();
            (kind, scope) = next;
            seen.push(kind);
        }
        assert_eq!(
            seen,
            [
                Kind::S3Buckets,
                Kind::S3Objects,
                Kind::S3Objects,
                Kind::S3Versions
            ]
        );
        let versions = demo.list(&target(), kind, &scope, None).await.unwrap();
        assert_eq!(versions.items.len(), 3);
        assert_eq!(
            versions.items[0].cells.len(),
            catalog::info(kind).columns.len()
        );
    }

    #[tokio::test]
    async fn stopping_an_instance_shows_in_the_list() {
        let demo = demo();
        let instances = demo
            .list(&target(), Kind::Ec2Instances, &Scope::Region, None)
            .await
            .unwrap();
        let web = &instances.items[0];
        demo.act(
            &target(),
            Kind::Ec2Instances,
            &Scope::Region,
            web,
            Action::Stop,
            &[],
        )
        .await
        .unwrap();
        let instances = demo
            .list(&target(), Kind::Ec2Instances, &Scope::Region, None)
            .await
            .unwrap();
        assert_eq!(instances.items[0].state.as_deref(), Some("stopped"));
    }

    #[tokio::test]
    async fn raw_json_from_the_cells() {
        let demo = demo();
        let instances = demo
            .list(&target(), Kind::Ec2Instances, &Scope::Region, None)
            .await
            .unwrap();
        let raw = demo
            .raw(
                &target(),
                Kind::Ec2Instances,
                &Scope::Region,
                &instances.items[0],
            )
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["PublicIp"], "203.0.113.10");
    }
}
