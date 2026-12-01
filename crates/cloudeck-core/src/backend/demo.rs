use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};

use super::{Backend, BackendError, Handover, Identity, Tail, aws::container_item};
use crate::{
    catalog,
    host::Container,
    model::{LogLine, LogSource, Outcome, Shell, Target},
    profiles::{Profile, ProfileKind},
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
    services::{
        bytes, cell_details, cloudfront,
        costs::{self, Costs, TagKey},
        dynamodb, eks, elb, secrets, sns, sqs, tags,
    },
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

    fn functions(&self) -> Vec<Item> {
        [
            (
                "shop-image-resize",
                "python3.13",
                512,
                30,
                4_210_331,
                40,
                "Resizes uploaded product images",
            ),
            (
                "shop-order-mailer",
                "nodejs22.x",
                256,
                15,
                1_802_114,
                3,
                "Sends order confirmations",
            ),
            (
                "shop-nightly-report",
                "java21",
                1024,
                300,
                18_440_902,
                200,
                "Nightly sales report",
            ),
        ]
        .iter()
        .map(
            |(name, runtime, memory, timeout, size, hours, description)| {
                Item::new(
                    *name,
                    *name,
                    vec![
                        Cell::text(*name),
                        Cell::muted(*runtime),
                        Cell::number(format!("{memory} MB"), *memory),
                        Cell::number(format!("{timeout} s"), *timeout),
                        Cell::number(bytes(*size as u64), *size),
                        Cell::time(Some(self.ago(*hours))),
                        Cell::muted(*description),
                    ],
                )
                .logs(LogSource::CloudWatch {
                    group: format!("/aws/lambda/{name}"),
                    stream: None,
                })
                .opens(Kind::LambdaVersions, Scope::Function((*name).to_owned()))
            },
        )
        .collect()
    }

    fn lambda_versions(&self, function: &str) -> Vec<Item> {
        [
            ("$LATEST", "", 3),
            ("3", "live", 30),
            ("2", "", 200),
            ("1", "", 900),
        ]
        .iter()
        .map(|(version, aliases, hours)| {
            Item::new(
                *version,
                format!("{function}:{version}"),
                vec![
                    Cell::text(*version),
                    Cell::text(*aliases),
                    Cell::empty(),
                    Cell::number("4.2 MB", 4_210_331),
                    Cell::time(Some(self.ago(*hours))),
                ],
            )
        })
        .collect()
    }

    fn log_groups(&self) -> Vec<Item> {
        [
            ("/aws/lambda/shop-image-resize", 1_204_331, Some(30), 40),
            ("/aws/lambda/shop-nightly-report", 88_102, Some(14), 200),
            ("/aws/lambda/shop-order-mailer", 402_118, None, 300),
            ("/shop/caddy-access", 98_331_002, Some(90), 400),
        ]
        .iter()
        .map(|(name, stored, retention, hours)| {
            Item::new(
                *name,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::number(bytes(*stored as u64), *stored),
                    match retention {
                        Some(days) => Cell::number(format!("{days} days"), *days),
                        None => Cell::text("never").tone(Tone::Warn),
                    },
                    Cell::muted("STANDARD"),
                    Cell::time(Some(self.ago(*hours))),
                ],
            )
            .opens(Kind::LogStreams, Scope::LogGroup((*name).to_owned()))
        })
        .collect()
    }

    fn log_streams(&self, group: &str) -> Vec<Item> {
        (0..4)
            .map(|index| {
                let name = if group.starts_with("/aws/lambda/") {
                    format!(
                        "2026/11/{}/[$LATEST]{:032x}",
                        30 - index,
                        0x5f1c_0000 + index
                    )
                } else {
                    format!("caddy/{:016x}", 0xa11c_e000 + index)
                };
                Item::new(
                    &name,
                    &name,
                    vec![
                        Cell::text(&name),
                        Cell::time(Some(self.ago(index * 24 + 1))),
                        Cell::time(Some(self.ago(index * 24 + 20))),
                    ],
                )
            })
            .collect()
    }

    fn repositories(&self) -> Vec<Item> {
        ["shop-api", "shop-web", "shop-worker"]
            .iter()
            .map(|name| {
                Item::new(
                    *name,
                    *name,
                    vec![
                        Cell::text(*name),
                        Cell::muted(format!(
                            "111122223333.dkr.ecr.eu-central-1.amazonaws.com/{name}"
                        )),
                        Cell::text("yes"),
                        Cell::muted("mutable"),
                        Cell::time(Some(self.ago(24 * 400))),
                    ],
                )
                .opens(Kind::EcrImages, Scope::Repository((*name).to_owned()))
            })
            .collect()
    }

    fn images(&self, repository: &str) -> Vec<Item> {
        let size = if repository == "shop-web" {
            29_669_993
        } else {
            241_952_533
        };
        [
            (
                "b7d3e015",
                3,
                Some(2),
                Cell::text("no findings").tone(Tone::Good),
            ),
            (
                "4f2a9c1e",
                50,
                Some(1),
                Cell::text("2 high, 5 medium").tone(Tone::Bad),
            ),
            (
                "91c0ffee",
                122,
                None,
                Cell::text("1 medium, 3 low").tone(Tone::Warn),
            ),
            ("", 122, None, Cell::muted("not scanned")),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (tag, hours, pulled, scan))| {
            let seed =
                0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(index as u64 + 7) ^ repository.len() as u64;
            let digest = format!("sha256:{}", format!("{seed:016x}").repeat(4));
            Item::new(
                &digest,
                if tag.is_empty() {
                    format!("sha256:{}", &digest[7..19])
                } else {
                    tag.to_owned()
                },
                vec![
                    if tag.is_empty() {
                        Cell::muted("<untagged>")
                    } else {
                        Cell::text(tag)
                    },
                    Cell::muted(format!("sha256:{}", &digest[7..19])),
                    Cell::number(bytes(size as u64), size),
                    Cell::time(Some(self.ago(hours))),
                    Cell::time(pulled.map(|hours| self.ago(hours))),
                    scan,
                ],
            )
            .state(tag)
        })
        .collect()
    }

    fn parameters(&self) -> Vec<Item> {
        [
            ("/acme-shop/prod/DB_PASSWORD", "SecureString", 4, 700),
            ("/acme-shop/prod/FEATURE_FLAGS", "StringList", 12, 30),
            ("/acme-shop/prod/SMTP_HOST", "String", 1, 2000),
            ("/acme-shop/prod/STRIPE_KEY", "SecureString", 2, 400),
        ]
        .iter()
        .map(|(name, kind, version, hours)| {
            Item::new(
                *name,
                *name,
                vec![
                    Cell::text(*name),
                    if *kind == "SecureString" {
                        Cell::text(*kind).tone(Tone::Accent)
                    } else {
                        Cell::muted(*kind)
                    },
                    Cell::number(version.to_string(), *version),
                    Cell::muted("Standard"),
                    Cell::time(Some(self.ago(*hours))),
                ],
            )
            .state(*kind)
        })
        .collect()
    }

    fn documents(&self) -> Vec<Item> {
        [
            ("acme-shop-backup", "YAML", "1", 2000),
            ("acme-shop-deploy", "JSON", "3", 900),
        ]
        .iter()
        .map(|(name, format, version, hours)| {
            Item::new(
                *name,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::muted("Command"),
                    Cell::muted(*format),
                    Cell::number(*version, version.parse().unwrap_or_default()),
                    Cell::time(Some(self.ago(*hours))),
                ],
            )
        })
        .collect()
    }

    fn commands(&self) -> Vec<Item> {
        [
            ("acme-shop-deploy", "Success", "pipeline 4711", 49),
            ("AWS-RunShellScript", "Success", "cloudeck: containers", 2),
            ("AWS-RunShellScript", "Failed", "cloudeck: logs", 26),
            ("acme-shop-deploy", "Success", "pipeline 4710", 121),
        ]
        .iter()
        .enumerate()
        .map(|(index, (document, status, comment, hours))| {
            let id = format!("{:08x}-1c2d-4e5f-8a9b-{:012x}", 0x5eed_0000 + index, index);
            let tone = if *status == "Success" {
                Tone::Good
            } else {
                Tone::Bad
            };
            Item::new(
                &id,
                *document,
                vec![
                    Cell::time(Some(self.ago(*hours))),
                    Cell::text(*document),
                    Cell::muted(INSTANCES[0].id),
                    Cell::text(*status).tone(tone),
                    Cell::muted(*comment),
                ],
            )
            .state(INSTANCES[0].id)
        })
        .collect()
    }

    fn users(&self) -> Vec<Item> {
        [
            ("alice", "AIDAD3M0000000000001", Some(3), 24 * 300),
            ("backup-agent", "AIDAD3M0000000000002", None, 24 * 500),
            ("deploy-bot", "AIDAD3M0000000000003", None, 24 * 90),
        ]
        .iter()
        .map(|(name, id, used, created)| {
            Item::new(
                *name,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::muted(*id),
                    Cell::time(used.map(|hours| self.ago(hours))),
                    Cell::time(Some(self.ago(*created))),
                    Cell::muted(format!("arn:aws:iam::111122223333:user/{name}")),
                ],
            )
            .opens(
                Kind::IamAttachedPolicies,
                Scope::IamUser((*name).to_owned()),
            )
        })
        .collect()
    }

    fn roles(&self) -> Vec<Item> {
        [
            (
                "AWSBackupDefaultServiceRole",
                "/service-role/",
                1,
                "Provides AWS Backup permission to create backups",
            ),
            (
                "shop-api-task",
                "/",
                1,
                "Lets the shop API read its parameters",
            ),
            (
                "shop-ec2-ssm",
                "/",
                12,
                "Session Manager for the shop servers",
            ),
            (
                "AWSServiceRoleForECS",
                "/aws-service-role/ecs.amazonaws.com/",
                1,
                "Role to enable Amazon ECS to manage your cluster",
            ),
        ]
        .iter()
        .enumerate()
        .map(|(index, (name, path, hours, description))| {
            Item::new(
                *name,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::muted(*path),
                    Cell::number(format!("{hours} h"), *hours),
                    Cell::time(Some(self.ago(24 * (100 + 80 * index as i64)))),
                    Cell::muted(*description),
                ],
            )
            .opens(
                Kind::IamAttachedPolicies,
                Scope::IamRole((*name).to_owned()),
            )
        })
        .collect()
    }

    fn policies(&self) -> Vec<Item> {
        [
            ("old-ci-access", 0, 2, 24 * 800),
            ("shop-assets-read", 2, 3, 24 * 40),
            ("shop-deploy", 1, 1, 24 * 200),
        ]
        .iter()
        .map(|(name, attached, version, hours)| {
            let arn = format!("arn:aws:iam::111122223333:policy/{name}");
            Item::new(
                &arn,
                *name,
                vec![
                    Cell::text(*name),
                    if *attached == 0 {
                        Cell::number("0", 0).tone(Tone::Muted)
                    } else {
                        Cell::number(attached.to_string(), *attached)
                    },
                    Cell::number(format!("v{version}"), *version),
                    Cell::time(Some(self.ago(*hours))),
                    Cell::muted(&arn),
                ],
            )
        })
        .collect()
    }

    fn attached_policies(&self) -> Vec<Item> {
        let managed = |name: &str, arn: String, aws: bool| {
            Item::new(
                &arn,
                name,
                vec![
                    Cell::text(name),
                    if aws {
                        Cell::muted("AWS managed")
                    } else {
                        Cell::text("managed")
                    },
                    Cell::muted(&arn),
                ],
            )
            .state("managed")
        };
        vec![
            managed(
                "AmazonSSMManagedInstanceCore",
                "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore".into(),
                true,
            ),
            managed(
                "shop-assets-read",
                "arn:aws:iam::111122223333:policy/shop-assets-read".into(),
                false,
            ),
            Item::new(
                "allow-parameters",
                "allow-parameters",
                vec![
                    Cell::text("allow-parameters"),
                    Cell::text("inline").tone(Tone::Accent),
                    Cell::empty(),
                ],
            )
            .state("inline"),
        ]
    }

    fn access_keys(&self) -> Vec<Item> {
        [
            ("AKIAD3M0000000000001", "Active", 24 * 120, Some(2), "s3"),
            (
                "AKIAD3M0000000000002",
                "Inactive",
                24 * 700,
                Some(24 * 400),
                "ec2",
            ),
        ]
        .iter()
        .map(|(id, status, created, used, service)| {
            Item::new(
                *id,
                *id,
                vec![
                    Cell::text(*id),
                    Cell::text(*status).tone(if *status == "Active" {
                        Tone::Good
                    } else {
                        Tone::Muted
                    }),
                    Cell::time(Some(self.ago(*created))),
                    Cell::time(used.map(|hours| self.ago(hours))),
                    Cell::muted(*service),
                ],
            )
            .state(*status)
        })
        .collect()
    }

    fn databases(&self) -> Vec<Item> {
        [
            (
                "shop-db",
                "postgres 18.1",
                "db.t4g.medium",
                50,
                "eu-central-1a",
                24 * 400,
            ),
            (
                "shop-analytics",
                "mysql 8.4.6",
                "db.t4g.small",
                20,
                "eu-central-1b",
                24 * 90,
            ),
        ]
        .iter()
        .map(|(name, engine, class, storage, zone, hours)| {
            let status = self.state().states.get(*name).cloned().unwrap_or_else(|| {
                if *name == "shop-db" {
                    "available"
                } else {
                    "stopped"
                }
                .into()
            });
            Item::new(
                *name,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::text(*engine),
                    Cell::muted(*class),
                    Cell::text(&status).tone(match status.as_str() {
                        "available" => Tone::Good,
                        "stopped" => Tone::Muted,
                        _ => Tone::Warn,
                    }),
                    Cell::number(format!("{storage} GiB"), *storage),
                    Cell::muted(*zone),
                    Cell::time(Some(self.ago(*hours))),
                ],
            )
            .state(status)
            .opens(Kind::RdsSnapshots, Scope::Database((*name).to_owned()))
        })
        .collect()
    }

    fn db_snapshots(&self, database: &str) -> Vec<Item> {
        let mut items: Vec<Item> = (0..3)
            .map(|day| {
                let id = format!("rds:{database}-2026-11-{:02}-03-10", 30 - day);
                (id, "automated", 9 + 24 * day)
            })
            .chain([(format!("{database}-before-upgrade"), "manual", 24 * 60)])
            .map(|(id, kind, hours)| {
                Item::new(
                    &id,
                    &id,
                    vec![
                        Cell::text(&id),
                        Cell::muted(kind),
                        Cell::text("available").tone(Tone::Good),
                        Cell::number("50 GiB", 50),
                        Cell::time(Some(self.ago(hours))),
                    ],
                )
                .state(kind)
            })
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.cells[4].sort.clone()));
        items
    }

    fn clusters(&self) -> Vec<Item> {
        let arn = "arn:aws:ecs:eu-central-1:111122223333:cluster/shop";
        vec![
            Item::new(
                arn,
                "shop",
                vec![
                    Cell::text("shop"),
                    Cell::text("ACTIVE").tone(Tone::Good),
                    Cell::number("3", 3),
                    Cell::number("4", 4),
                    Cell::number("1", 1),
                    Cell::number("0", 0),
                ],
            )
            .opens(Kind::EcsServices, Scope::Cluster(arn.to_owned())),
        ]
    }

    fn ecs_services(&self, cluster: &str) -> Vec<Item> {
        [
            ("shop-api", 2, 2, "completed", 42),
            ("shop-web", 1, 2, "in progress", 17),
            ("shop-worker", 1, 1, "completed", 9),
        ]
        .iter()
        .map(|(name, running, desired, rollout, revision)| {
            Item::new(
                *name,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::text("ACTIVE"),
                    Cell::number(format!("{running}/{desired}"), *running).tone(
                        if running < desired {
                            Tone::Warn
                        } else {
                            Tone::Good
                        },
                    ),
                    Cell::text(*rollout).tone(if *rollout == "completed" {
                        Tone::Good
                    } else {
                        Tone::Accent
                    }),
                    Cell::muted("FARGATE"),
                    Cell::muted(format!("{name}:{revision}")),
                ],
            )
            .state(desired.to_string())
            .logs(LogSource::CloudWatch {
                group: format!("/ecs/{name}"),
                stream: None,
            })
            .opens(
                Kind::EcsTasks,
                Scope::Service {
                    cluster: cluster.to_owned(),
                    service: (*name).to_owned(),
                },
            )
        })
        .collect()
    }

    fn tasks(&self, cluster: &str, service: &str) -> Vec<Item> {
        let revision = match service {
            "shop-api" => 42,
            "shop-web" => 17,
            _ => 9,
        };
        let container = service.trim_start_matches("shop-");
        [
            ("RUNNING", "healthy", 30, ""),
            ("RUNNING", "healthy", 29, ""),
            (
                "STOPPED",
                "unknown",
                1,
                "Essential container in task exited",
            ),
        ]
        .iter()
        .enumerate()
        .map(|(index, (status, health, hours, reason))| {
            let seed = 0x5eed_0000_u64 + (service.len() * 16 + index) as u64;
            let id = format!("{seed:016x}{:016x}", seed.wrapping_mul(0x9e37_79b9));
            let arn = format!("arn:aws:ecs:eu-central-1:111122223333:task/shop/{id}");
            let mut item = Item::new(
                &arn,
                &id,
                vec![
                    Cell::text(&id),
                    Cell::text(*status).tone(if *status == "RUNNING" {
                        Tone::Good
                    } else {
                        Tone::Muted
                    }),
                    Cell::text(*health).tone(if *health == "healthy" {
                        Tone::Good
                    } else {
                        Tone::Muted
                    }),
                    Cell::muted(format!("{service}:{revision}")),
                    Cell::time(Some(self.ago(*hours))),
                    Cell::text(*reason).tone(Tone::Warn),
                ],
            )
            .state(*status)
            .logs(LogSource::CloudWatch {
                group: format!("/ecs/{service}"),
                stream: Some(format!("ecs/{container}/{id}")),
            });
            if *status == "RUNNING" {
                item = item.shell(Shell::Task {
                    cluster: cluster.to_owned(),
                    task: arn.clone(),
                    container: container.to_owned(),
                });
            }
            item
        })
        .collect()
    }

    fn zones(&self) -> Vec<Item> {
        [
            (
                "Z0D3M000000000000001",
                "acme-shop.example",
                false,
                9,
                "the shop",
            ),
            ("Z0D3M000000000000002", "internal.acme", true, 4, "VPC only"),
        ]
        .iter()
        .map(|(id, name, private, records, comment)| {
            Item::new(
                *id,
                *name,
                vec![
                    Cell::text(*name),
                    if *private {
                        Cell::text("private").tone(Tone::Accent)
                    } else {
                        Cell::muted("public")
                    },
                    Cell::number(records.to_string(), *records),
                    Cell::muted(*id),
                    Cell::muted(*comment),
                ],
            )
            .state(if *private { "private" } else { "public" })
            .opens(Kind::Route53Records, Scope::Zone((*id).to_owned()))
        })
        .collect()
    }

    fn records(&self, zone: &str) -> Vec<Item> {
        let apex = if zone.ends_with('2') {
            "internal.acme"
        } else {
            "acme-shop.example"
        };
        // name, type, TTL, value, routing, state
        type Record<'a> = (String, &'a str, Option<i64>, String, &'a str, &'a str);
        let records: Vec<Record> = vec![
            (
                apex.into(),
                "SOA",
                Some(900),
                "ns-1.awsdns-01.org. awsdns-hostmaster.amazon.com. 1 7200 900 1209600 86400".into(),
                "",
                "apex",
            ),
            (
                apex.into(),
                "NS",
                Some(172_800),
                "ns-1.awsdns-01.org., ns-2.awsdns-02.co.uk., ns-3.awsdns-03.com., ns-4.awsdns-04.net."
                    .into(),
                "",
                "apex",
            ),
            (
                apex.into(),
                "A",
                None,
                "alias → shop-alb-1234567890.eu-central-1.elb.amazonaws.com".into(),
                "",
                "alias",
            ),
            (
                apex.into(),
                "MX",
                Some(3600),
                "10 mail.acme-shop.example.".into(),
                "",
                "simple",
            ),
            (
                apex.into(),
                "TXT",
                Some(300),
                r#""v=spf1 include:amazonses.com -all""#.into(),
                "",
                "simple",
            ),
            (
                format!("api.{apex}"),
                "A",
                Some(60),
                "203.0.113.10".into(),
                "weighted 90",
                "routed",
            ),
            (
                format!("api.{apex}"),
                "A",
                Some(60),
                "203.0.113.11".into(),
                "weighted 10",
                "routed",
            ),
            (
                format!("www.{apex}"),
                "CNAME",
                Some(300),
                apex.into(),
                "",
                "simple",
            ),
        ];
        records
            .into_iter()
            .enumerate()
            .map(|(index, (name, kind, ttl, value, routing, state))| {
                let set = (!routing.is_empty()).then(|| format!("api-{index}"));
                Item::new(
                    catalog::RecordId::format(&format!("{name}."), kind, set.as_deref()),
                    &name,
                    vec![
                        Cell::text(&name),
                        Cell::text(kind).tone(Tone::Accent),
                        match ttl {
                            Some(ttl) => Cell::number(ttl.to_string(), ttl),
                            None => Cell::empty(),
                        },
                        if state == "alias" {
                            Cell::muted(value)
                        } else {
                            Cell::text(value)
                        },
                        Cell::muted(routing),
                    ],
                )
                .state(state)
            })
            .collect()
    }

    fn vaults(&self) -> Vec<Item> {
        [("Default", 14, false, 24 * 600), ("shop-vault", 30, true, 24 * 300)]
            .iter()
            .map(|(name, points, locked, hours)| {
                Item::new(
                    *name,
                    *name,
                    vec![
                        Cell::text(*name),
                        Cell::number(points.to_string(), *points),
                        if *locked {
                            Cell::text("yes").tone(Tone::Good)
                        } else {
                            Cell::muted("no")
                        },
                        Cell::time(Some(self.ago(*hours))),
                        Cell::muted(
                            "arn:aws:kms:eu-central-1:111122223333:key/0d3m0000-0000-4000-8000-000000000001",
                        ),
                    ],
                )
                .opens(Kind::BackupRecoveryPoints, Scope::Vault((*name).to_owned()))
            })
            .collect()
    }

    fn recovery_points(&self, vault: &str) -> Vec<Item> {
        [
            ("shop-db", "RDS", "COMPLETED", 2_431_118_000_i64, 9),
            ("shop-web-1", "EC2", "COMPLETED", 31_800_000_000, 10),
            ("shop-db", "RDS", "COMPLETED", 2_401_552_000, 33),
            ("shop-web-1", "EC2", "COMPLETED", 31_650_000_000, 34),
        ]
        .iter()
        .enumerate()
        .map(|(index, (name, kind, status, size, hours))| {
            let arn = format!(
                "arn:aws:backup:eu-central-1:111122223333:recovery-point:{vault}-0d3m-{index:04}"
            );
            Item::new(
                &arn,
                *name,
                vec![
                    Cell::text(*name),
                    Cell::muted(*kind),
                    Cell::text(*status).tone(Tone::Good),
                    Cell::number(bytes(*size as u64), *size),
                    Cell::time(Some(self.ago(*hours))),
                    Cell::time(Some(self.ago(hours - 24 * 35))),
                ],
            )
        })
        .collect()
    }

    fn backup_jobs(&self) -> Vec<Item> {
        [
            ("shop-db", "RDS", "RUNNING", 0_i64, "", 1),
            ("shop-db", "RDS", "COMPLETED", 2_431_118_000, "", 9),
            ("shop-web-1", "EC2", "COMPLETED", 31_800_000_000, "", 10),
            (
                "shop-assets",
                "S3",
                "FAILED",
                0,
                "Access denied: the role cannot read the bucket",
                11,
            ),
        ]
        .iter()
        .enumerate()
        .map(|(index, (name, kind, state, size, message, hours))| {
            let id = format!("0d3m0000-0000-4000-8000-{index:012}");
            Item::new(
                &id,
                *name,
                vec![
                    Cell::time(Some(self.ago(*hours))),
                    Cell::text(*name),
                    Cell::muted(*kind),
                    Cell::text(*state).tone(match *state {
                        "COMPLETED" => Tone::Good,
                        "FAILED" => Tone::Bad,
                        _ => Tone::Accent,
                    }),
                    if *size > 0 {
                        Cell::number(bytes(*size as u64), *size)
                    } else {
                        Cell::empty()
                    },
                    Cell::muted("shop-vault"),
                    Cell::muted(*message),
                ],
            )
            .state(*state)
        })
        .collect()
    }

    fn tables(&self) -> Vec<Item> {
        [
            (
                "shop-orders",
                18_244_i64,
                9_612_000_i64,
                "on demand",
                24 * 400,
            ),
            ("shop-sessions", 1_203, 310_400, "on demand", 24 * 300),
            (
                "shop-carts-archive",
                260_118,
                88_400_000,
                "provisioned",
                24 * 700,
            ),
        ]
        .iter()
        .map(|(name, items, size, billing, hours)| {
            dynamodb::table_item(
                name,
                "ACTIVE",
                Some(*items),
                Some(*size),
                billing,
                Some(self.ago(*hours)),
            )
        })
        .collect()
    }

    fn table_items(&self, table: &str) -> Vec<Item> {
        if table != "shop-orders" {
            let key = vec!["id".to_owned()];
            return (1..=3)
                .map(|n| {
                    let item = serde_json::json!({ "id": format!("{table}-{n}"), "updatedAt": "2026-11-28T09:12:00Z" });
                    dynamodb::item_row(&key, item.as_object().expect("an object"))
                })
                .collect();
        }
        let key = vec!["orderId".to_owned()];
        [
            ("o-1042", "c-7", 89.90, "paid", 2),
            ("o-1043", "c-12", 24.50, "shipped", 1),
            ("o-1044", "c-7", 312.00, "paid", 4),
            ("o-1045", "c-31", 15.00, "cancelled", 1),
            ("o-1046", "c-9", 54.80, "pending", 3),
        ]
        .iter()
        .map(|(id, customer, total, status, lines)| {
            let item = serde_json::json!({
                "orderId": id,
                "customerId": customer,
                "total": total,
                "status": status,
                "lines": lines,
                "giftWrap": false,
                "createdAt": "2026-11-29T14:03:11Z",
            });
            dynamodb::item_row(&key, item.as_object().expect("an object"))
        })
        .collect()
    }

    fn queues(&self) -> Vec<Item> {
        [
            (
                "shop-orders",
                [12, 3, 0],
                "shop-orders-dlq after 5",
                24 * 400,
            ),
            ("shop-orders-dlq", [2, 0, 0], "", 24 * 400),
            ("shop-mail.fifo", [0, 0, 0], "", 24 * 120),
        ]
        .iter()
        .map(|(name, counts, dead_letter, hours)| {
            sqs::queue_item(
                &format!("https://sqs.eu-central-1.amazonaws.com/111122223333/{name}"),
                *counts,
                dead_letter,
                Some(self.ago(*hours)),
            )
        })
        .collect()
    }

    fn topics(&self) -> Vec<Item> {
        [
            ("shop-alerts", 2, 1, "Shop alerts"),
            ("shop-order-events", 1, 0, ""),
        ]
        .iter()
        .map(|(name, confirmed, pending, display)| {
            sns::topic_item(
                &format!("arn:aws:sns:eu-central-1:111122223333:{name}"),
                *confirmed,
                *pending,
                display,
            )
        })
        .collect()
    }

    fn subscriptions(&self, topic: &str) -> Vec<Item> {
        let arn = |n: u8| format!("{topic}:0d3m0000-0000-4000-8000-00000000000{n}");
        vec![
            sns::subscription_item(&arn(1), "email", "ops@example.com"),
            sns::subscription_item(
                &arn(2),
                "sqs",
                "arn:aws:sqs:eu-central-1:111122223333:shop-orders",
            ),
            sns::subscription_item("PendingConfirmation", "email", "oncall@example.com"),
        ]
    }

    fn eks_clusters(&self) -> Vec<Item> {
        vec![eks::cluster_item(
            "shop-k8s",
            "1.31",
            "ACTIVE",
            eks::endpoint(true, true),
            Some(self.ago(24 * 200)),
        )]
    }

    fn node_groups(&self) -> Vec<Item> {
        vec![
            eks::node_group_item(
                "workers",
                "ACTIVE",
                "t4g.large",
                [3, 2, 6],
                "ON_DEMAND",
                "1.31",
            ),
            eks::node_group_item(
                "spot-batch",
                "ACTIVE",
                "m7g.large, m6g.large",
                [0, 0, 10],
                "SPOT",
                "1.31",
            ),
        ]
    }

    fn load_balancers(&self) -> Vec<Item> {
        [
            (
                "app/shop-alb/50dc6c495c0c9188",
                "shop-alb",
                "application",
                "internet-facing",
            ),
            (
                "net/intranet-nlb/73e2d6bc24d8a067",
                "intranet-nlb",
                "network",
                "internal",
            ),
        ]
        .iter()
        .map(|(id, name, kind, scheme)| {
            elb::load_balancer_item(
                &format!(
                    "arn:aws:elasticloadbalancing:eu-central-1:111122223333:loadbalancer/{id}"
                ),
                name,
                kind,
                scheme,
                "active",
                &format!("{name}-1234567890.eu-central-1.elb.amazonaws.com"),
                Some(self.ago(24 * 380)),
            )
        })
        .collect()
    }

    fn target_groups(&self, load_balancer: &str) -> Vec<Item> {
        let group = |name: &str| {
            format!(
                "arn:aws:elasticloadbalancing:eu-central-1:111122223333:targetgroup/{name}/6d0ecf831eec9f09"
            )
        };
        if load_balancer.contains("/net/") {
            return vec![elb::target_group_item(
                &group("intranet-tcp"),
                "intranet-tcp",
                "TCP:443",
                "instance",
                Some((1, 1)),
                "TCP",
            )];
        }
        vec![
            elb::target_group_item(
                &group("shop-web"),
                "shop-web",
                "HTTP:80",
                "instance",
                Some((2, 2)),
                "HTTP /health",
            ),
            elb::target_group_item(
                &group("shop-api"),
                "shop-api",
                "HTTP:8080",
                "ip",
                Some((1, 2)),
                "HTTP /healthz",
            ),
        ]
    }

    fn targets(&self, group: &str) -> Vec<Item> {
        if group.contains("/shop-api/") {
            return vec![
                elb::target_item("172.31.14.15", Some(8080), "eu-central-1a", "healthy", ""),
                elb::target_item(
                    "172.31.22.40",
                    Some(8080),
                    "eu-central-1b",
                    "unhealthy",
                    "Health checks failed with these codes: [502]",
                ),
            ];
        }
        vec![
            elb::target_item(
                "i-0a1b2c3d4e5f60001",
                Some(80),
                "eu-central-1a",
                "healthy",
                "",
            ),
            elb::target_item(
                "i-0a1b2c3d4e5f60002",
                Some(80),
                "eu-central-1b",
                "healthy",
                "",
            ),
        ]
    }

    fn secrets(&self) -> Vec<Item> {
        [
            (
                "shop/db-password-a1B2c3",
                "shop/db-password",
                true,
                30,
                2,
                "Password of shop-db",
            ),
            (
                "shop/stripe-api-key-Zx9Yw8",
                "shop/stripe-api-key",
                false,
                24 * 8,
                1,
                "Stripe secret key",
            ),
            (
                "intranet/ldap-bind-Q1w2E3",
                "intranet/ldap-bind",
                false,
                24 * 300,
                24 * 6,
                "",
            ),
        ]
        .iter()
        .map(|(id, name, rotation, changed, accessed, description)| {
            secrets::secret_item(
                &format!("arn:aws:secretsmanager:eu-central-1:111122223333:secret:{id}"),
                name,
                *rotation,
                Some(self.ago(*changed)),
                Some(self.ago(*accessed)),
                description,
            )
        })
        .collect()
    }

    fn distributions(&self) -> Vec<Item> {
        vec![
            cloudfront::distribution_item(
                "E2DEMO0000001",
                &["shop.example.com", "www.shop.example.com"],
                "d1demo0000001.cloudfront.net",
                &[
                    "shop-alb-1234567890.eu-central-1.elb.amazonaws.com",
                    "acme-shop-assets.s3.eu-central-1.amazonaws.com",
                ],
                "Deployed",
                true,
            ),
            cloudfront::distribution_item(
                "E2DEMO0000002",
                &[],
                "d2demo0000002.cloudfront.net",
                &["acme-logs-archive.s3.us-east-1.amazonaws.com"],
                "Deployed",
                false,
            ),
        ]
    }

    fn invalidations(&self) -> Vec<Item> {
        vec![
            cloudfront::invalidation_item(
                "I2DEMO00000000000000000001",
                "Completed",
                Some(self.ago(2)),
            ),
            cloudfront::invalidation_item(
                "I2DEMO00000000000000000002",
                "Completed",
                Some(self.ago(30)),
            ),
        ]
    }

    fn cost_months(&self) -> Vec<Item> {
        let today = costs::today(self.now());
        let start = today.first_of_month();
        let amounts = [
            301.18, 296.40, 310.02, 305.77, 322.15, 318.90, 331.42, 329.05, 342.88, 355.10, 361.73,
            248.36,
        ];
        let periods = (0..12)
            .rev()
            .map(|back| {
                (start - jiff::ToSpan::months(back))
                    .strftime("%Y-%m-%d")
                    .to_string()
            })
            .collect();
        costs::month_items(
            &Costs {
                unit: "USD".into(),
                periods,
                rows: vec![("total".into(), amounts.to_vec())],
            },
            today,
        )
    }

    fn cost_groups(&self, scope: &Scope, tag: Option<&str>) -> Vec<Item> {
        let rows: &[(&str, f64, f64)] = match tag {
            Some(_) => &[
                ("Project$acme-shop", 318.20, 214.90),
                ("Project$intranet", 21.44, 14.80),
                ("Project$", 22.09, 18.66),
            ],
            None => &[
                ("Amazon Elastic Compute Cloud - Compute", 121.90, 82.11),
                ("Amazon Relational Database Service", 88.42, 59.70),
                ("Amazon Elastic Container Service", 54.12, 37.96),
                ("EC2 - Other", 31.07, 20.83),
                ("Amazon Simple Storage Service", 24.51, 17.02),
                ("AmazonCloudWatch", 12.33, 8.41),
                ("AWS Backup", 9.68, 6.35),
                ("Amazon Route 53", 2.04, 1.52),
                ("AWS Key Management Service", 1.00, 0.67),
                ("AWS Cost Explorer", 0.12, 0.08),
            ],
        };
        let current = costs::today(self.now()).strftime("%Y-%m").to_string();
        let complete = matches!(scope, Scope::Month(month) if *month < current);
        // a whole month, and the part of the current one
        let amounts = |full: f64, part: f64| {
            if complete {
                vec![full * 0.97, full]
            } else {
                vec![full, part]
            }
        };
        costs::group_items(
            &Costs {
                unit: "USD".into(),
                periods: vec!["before".into(), "month".into()],
                rows: rows
                    .iter()
                    .map(|(key, full, part)| ((*key).to_owned(), amounts(*full, *part)))
                    .collect(),
            },
            complete,
            tag,
        )
    }

    fn cost_tags(&self) -> Vec<Item> {
        let tag = |key: &str, kind: &str| TagKey {
            key: key.into(),
            kind: kind.into(),
            last_used: Some(self.ago(24).to_string()),
        };
        costs::tag_items(&[
            tag("aws:createdBy", "AWSGenerated"),
            tag("Environment", "UserDefined"),
            tag("Project", "UserDefined"),
        ])
    }

    fn tag_keys(&self) -> Vec<Item> {
        [
            "aws:cloudformation:stack-name",
            "Environment",
            "Name",
            "Project",
        ]
        .iter()
        .map(|key| tags::key_item(key))
        .collect()
    }

    fn tag_values(&self, key: &str) -> Vec<Item> {
        let values: Vec<&str> = match key {
            "Project" => vec!["acme-shop", "intranet"],
            "Environment" => vec!["prod", "staging"],
            "Name" => INSTANCES.iter().map(|instance| instance.name).collect(),
            _ => vec![],
        };
        values
            .into_iter()
            .map(|value| tags::value_item(key, value))
            .collect()
    }

    /// Everything of the demo carries `Project`; the bastion belongs to the intranet.
    fn tagged(&self, key: &str, value: Option<&str>) -> Vec<Item> {
        let arn = |service: &str, resource: String| {
            format!("arn:aws:{service}:eu-central-1:111122223333:{resource}")
        };
        let mut resources: Vec<(String, Option<&str>, &str)> = INSTANCES
            .iter()
            .map(|instance| {
                let project = if instance.name == "bastion" {
                    "intranet"
                } else {
                    "acme-shop"
                };
                (
                    arn("ec2", format!("instance/{}", instance.id)),
                    Some(instance.name),
                    project,
                )
            })
            .collect();
        resources.extend([
            (
                "arn:aws:s3:::acme-shop-assets".to_owned(),
                None,
                "acme-shop",
            ),
            (
                "arn:aws:s3:::acme-shop-backups".to_owned(),
                None,
                "acme-shop",
            ),
            (
                arn("lambda", "function:shop-image-resize".into()),
                None,
                "acme-shop",
            ),
            (
                arn("lambda", "function:shop-order-mailer".into()),
                None,
                "acme-shop",
            ),
            (arn("rds", "db:shop-db".into()), None, "acme-shop"),
            (arn("ecs", "cluster/shop".into()), None, "acme-shop"),
            (
                arn("ecs", "service/shop/shop-api".into()),
                None,
                "acme-shop",
            ),
            (
                arn("logs", "log-group:/shop/caddy-access".into()),
                None,
                "acme-shop",
            ),
            (arn("ecr", "repository/shop-api".into()), None, "acme-shop"),
            (
                arn("backup", "backup-vault:shop-vault".into()),
                None,
                "acme-shop",
            ),
            (arn("sns", "shop-alerts".into()), None, "acme-shop"),
            (
                arn("dynamodb", "table/shop-orders".into()),
                None,
                "acme-shop",
            ),
            (arn("sqs", "shop-orders".into()), None, "acme-shop"),
            (arn("eks", "cluster/shop-k8s".into()), None, "acme-shop"),
            (
                arn(
                    "elasticloadbalancing",
                    "loadbalancer/app/shop-alb/50dc6c495c0c9188".into(),
                ),
                None,
                "acme-shop",
            ),
            (
                arn("secretsmanager", "secret:shop/db-password-a1B2c3".into()),
                None,
                "acme-shop",
            ),
            (
                "arn:aws:cloudfront::111122223333:distribution/E2DEMO0000001".to_owned(),
                Some("shop.example.com"),
                "acme-shop",
            ),
        ]);
        if key != "Project" {
            return Vec::new();
        }
        resources
            .into_iter()
            .filter(|(_, _, project)| value.is_none_or(|value| value == *project))
            .map(|(arn, name, project)| tags::resource_item(&arn, name, project))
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
            (Kind::LambdaFunctions, _) => self.functions(),
            (Kind::LambdaVersions, Scope::Function(function)) => self.lambda_versions(function),
            (Kind::LogGroups, _) => self.log_groups(),
            (Kind::LogStreams, Scope::LogGroup(group)) => self.log_streams(group),
            (Kind::EcrRepositories, _) => self.repositories(),
            (Kind::EcrImages, Scope::Repository(repository)) => self.images(repository),
            (Kind::SsmParameters, _) => self.parameters(),
            (Kind::SsmDocuments, _) => self.documents(),
            (Kind::SsmCommands, _) => self.commands(),
            (Kind::IamUsers, _) => self.users(),
            (Kind::IamRoles, _) => self.roles(),
            (Kind::IamPolicies, _) => self.policies(),
            (Kind::IamAttachedPolicies, _) => self.attached_policies(),
            (Kind::IamAccessKeys, _) => self.access_keys(),
            (Kind::RdsInstances, _) => self.databases(),
            (Kind::RdsSnapshots, Scope::Database(database)) => self.db_snapshots(database),
            (Kind::EcsClusters, _) => self.clusters(),
            (Kind::EcsServices, Scope::Cluster(cluster)) => self.ecs_services(cluster),
            (Kind::EcsTasks, Scope::Service { cluster, service }) => self.tasks(cluster, service),
            (Kind::Route53Zones, _) => self.zones(),
            (Kind::Route53Records, Scope::Zone(zone)) => self.records(zone),
            (Kind::BackupVaults, _) => self.vaults(),
            (Kind::BackupRecoveryPoints, Scope::Vault(vault)) => self.recovery_points(vault),
            (Kind::BackupJobs, _) => self.backup_jobs(),
            (Kind::DynamoTables, _) => self.tables(),
            (Kind::DynamoItems, Scope::Table(table)) => self.table_items(table),
            (Kind::SqsQueues, _) => self.queues(),
            (Kind::SnsTopics, _) => self.topics(),
            (Kind::SnsSubscriptions, Scope::Topic(topic)) => self.subscriptions(topic),
            (Kind::EksClusters, _) => self.eks_clusters(),
            (Kind::EksNodeGroups, Scope::EksCluster(_)) => self.node_groups(),
            (Kind::LoadBalancers, _) => self.load_balancers(),
            (Kind::TargetGroups, Scope::LoadBalancer(arn)) => self.target_groups(arn),
            (Kind::Targets, Scope::TargetGroup(arn)) => self.targets(arn),
            (Kind::Secrets, _) => self.secrets(),
            (Kind::Distributions, _) => self.distributions(),
            (Kind::Invalidations, Scope::Distribution(_)) => self.invalidations(),
            (Kind::CostMonths, _) => self.cost_months(),
            (Kind::CostServices, scope) => self.cost_groups(scope, None),
            (Kind::CostTags, _) => self.cost_tags(),
            (Kind::CostTagValues, Scope::CostTag(key)) => self.cost_groups(scope, Some(key)),
            (Kind::TagKeys, _) => self.tag_keys(),
            (Kind::TagValues, Scope::TagKey(key)) => self.tag_values(key),
            (Kind::TaggedResources, Scope::Tag { key, value }) => {
                self.tagged(key, value.as_deref())
            }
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
        if kind == Kind::DynamoItems {
            return Ok(dynamodb::item_details(item));
        }
        let mut sections = cell_details(kind, item).sections;
        if matches!(kind, Kind::IamPolicies | Kind::IamAttachedPolicies) {
            sections.push(Section {
                title: "Document".into(),
                fields: vec![("Statement".into(), demo_policy())],
            });
        }
        if matches!(
            kind,
            Kind::Ec2Instances | Kind::S3Buckets | Kind::RdsInstances
        ) {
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
            (Kind::RdsInstances, Action::Start) => {
                set_state("available");
                Outcome::message(format!("Starting {}", item.name))
            }
            (Kind::RdsInstances, Action::Stop) => {
                set_state("stopped");
                Outcome::message(format!(
                    "Stopping {}; AWS starts it again after 7 days",
                    item.name
                ))
            }
            (_, Action::UpdateKubeconfig) => Outcome::message(format!(
                "Demo: added arn:aws:eks:eu-central-1:111122223333:cluster/{} to ~/.kube/config",
                item.id
            )),
            (_, Action::ShowDocument) => Outcome {
                message: format!("Document of {}", item.name),
                output: Some((format!("Policy · {}", item.name), demo_policy())),
                ..Outcome::default()
            },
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
                    ..Outcome::default()
                }
            }
            (_, Action::Download) => Outcome::message(format!(
                "Demo: {} would be saved as {}",
                item.name,
                inputs.first().map(String::as_str).unwrap_or_default()
            )),
            (_, Action::Invoke) => Outcome {
                message: format!("{} ran: status 200", item.name),
                output: Some((
                    format!("Invoked {}", item.name),
                    format!(
                        "Status    200\nVersion   $LATEST\n\nResponse\n{{\n  \"ok\": true,\n  \"processed\": 3\n}}\n\n\
                         Log (the last 4 KB)\nSTART RequestId: 5f1c Version: $LATEST\nprocessing {}\n\
                         END RequestId: 5f1c\nREPORT RequestId: 5f1c Duration: 182.41 ms Billed Duration: 183 ms\n",
                        inputs.first().map(String::as_str).unwrap_or("{}")
                    ),
                )),
                ..Outcome::default()
            },
            (_, Action::ShowValue) => Outcome {
                message: format!("Value of {}", item.name),
                output: Some((item.name.clone(), demo_value(item))),
                ..Outcome::default()
            },
            (_, Action::CopyValue) => Outcome {
                message: format!("Value of {} copied", item.name),
                clipboard: Some(demo_value(item)),
                ..Outcome::default()
            },
            (_, Action::ScanFindings) => Outcome {
                message: format!("7 findings in {}", item.name),
                output: Some((
                    format!("Scan findings · {}", item.name),
                    "HIGH (2)\n  CVE-2026-1234  openssl: buffer over-read in the X.509 parser\n  \
                     CVE-2026-2211  glibc: heap overflow in iconv\n\nMEDIUM (5)\n  CVE-2026-0420  \
                     zlib: crash on crafted input\n  CVE-2025-9001  curl: cookie leak on redirect\n  \
                     CVE-2025-8123  busybox: wget path traversal\n  CVE-2025-7710  ncurses: \
                     out-of-bounds read\n  CVE-2025-6602  expat: memory exhaustion\n"
                        .into(),
                )),
                ..Outcome::default()
            },
            (_, Action::CopyPullCommand) => {
                let repository = match scope {
                    Scope::Repository(repository) => repository.as_str(),
                    _ => "repository",
                };
                let reference = match item.state.as_deref() {
                    Some(tag) if !tag.is_empty() => format!(":{tag}"),
                    _ => format!("@{}", item.id),
                };
                let command =
                    format!("docker pull 111122223333.dkr.ecr.eu-central-1.amazonaws.com/{repository}{reference}");
                Outcome {
                    message: format!("Copied {command}"),
                    clipboard: Some(command),
                    ..Outcome::default()
                }
            }
            (_, action) => Outcome::message(format!("Demo: {action:?} done for {}", item.name)),
        })
    }

    async fn logs(
        &self,
        _target: &Target,
        source: &LogSource,
        since: Option<Timestamp>,
        _start: Timestamp,
        pattern: Option<&str>,
    ) -> Result<Vec<LogLine>, BackendError> {
        self.wait().await;
        let name = match source {
            LogSource::Container { container, .. } => container.as_str(),
            LogSource::CloudWatch { group, .. } => group.as_str(),
        };
        let now = self.now();
        let seconds = now.as_second().unsigned_abs();
        let line = |at: Timestamp, index: u64| LogLine {
            at: Some(at),
            text: log_text(name, index),
        };
        let lines: Vec<LogLine> = match since {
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
        };
        // a CloudWatch filter pattern, roughly: every term has to occur
        let terms: Vec<String> = pattern
            .unwrap_or_default()
            .split_whitespace()
            .map(|term| term.trim_matches('"').to_lowercase())
            .collect();
        Ok(lines
            .into_iter()
            .filter(|line| {
                terms
                    .iter()
                    .all(|term| line.text.to_lowercase().contains(term))
            })
            .collect())
    }

    async fn live_tail(&self, _target: &Target, group: &str) -> Result<Tail, BackendError> {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let group = group.to_owned();
        tokio::spawn(async move {
            let mut index = 0;
            loop {
                tokio::time::sleep(Duration::from_millis(900)).await;
                index += 1;
                let line = LogLine {
                    at: Some(Timestamp::now()),
                    text: log_text(&group, index),
                };
                if sender.send(Ok(vec![line])).is_err() {
                    return;
                }
            }
        });
        Ok(receiver)
    }

    fn shell(&self, _target: &Target, _shell: &Shell) -> Handover {
        Handover::Unsupported("the demo has nothing to open a shell on".into())
    }
}

fn log_text(source: &str, index: u64) -> String {
    let paths = [
        "/api/orders",
        "/api/cart",
        "/api/products?page=2",
        "/api/health",
        "/api/checkout",
    ];
    let path = paths[(index % paths.len() as u64) as usize];
    let millis = 7 + (index * 37) % 180;
    let request = format!("{:08x}", index.wrapping_mul(2_654_435_761) & 0xffff_ffff);
    match source {
        "shop-caddy-1" | "/shop/caddy-access" => {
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
        group if group.starts_with("/aws/lambda/") => match index % 4 {
            0 => format!("START RequestId: {request} Version: $LATEST"),
            1 => format!("INFO processing order {}", 1000 + index),
            2 => format!("END RequestId: {request}"),
            _ => format!(
                "REPORT RequestId: {request} Duration: {millis}.12 ms Billed Duration: {} ms Memory Used: 84 MB",
                millis + 1
            ),
        },
        _ => format!("INFO  GET {path} -> 200 ({millis} ms)"),
    }
}

/// A made-up policy document, pretty JSON as the AWS backend gives it.
fn demo_policy() -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "ReadAssets",
                "Effect": "Allow",
                "Action": ["s3:GetObject", "s3:ListBucket"],
                "Resource": [
                    "arn:aws:s3:::acme-shop-assets",
                    "arn:aws:s3:::acme-shop-assets/*"
                ]
            },
            {
                "Sid": "NeverDelete",
                "Effect": "Deny",
                "Action": "s3:DeleteObject",
                "Resource": "arn:aws:s3:::acme-shop-assets/invoices/*"
            }
        ]
    }))
    .unwrap_or_default()
}

/// The made-up value of a parameter.
fn demo_value(item: &Item) -> String {
    if item.id.starts_with("arn:aws:secretsmanager:") {
        return "{\n  \"username\": \"shop\",\n  \"password\": \"demo-only-not-real\"\n}".into();
    }
    match item.state.as_deref() {
        Some("SecureString") => "s3cr3t-demo-value".into(),
        Some("StringList") => "checkout-v2,new-search".into(),
        _ => "smtp.example.com".into(),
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
    async fn the_lists_below_have_items_and_matching_columns() {
        let demo = demo();
        for top in [
            Kind::DynamoTables,
            Kind::SnsTopics,
            Kind::EksClusters,
            Kind::LoadBalancers,
            Kind::Distributions,
        ] {
            let (mut kind, mut scope) = (top, Scope::Region);
            // e.g. load balancer → target groups → targets
            while let Some((below, below_scope)) = demo
                .list(&target(), kind, &scope, None)
                .await
                .unwrap()
                .items
                .iter()
                .find_map(|item| item.open.clone())
            {
                let page = demo.list(&target(), below, &below_scope, None).await;
                let page = page.unwrap_or_else(|error| panic!("{below:?}: {error}"));
                assert!(!page.items.is_empty(), "{below:?}");
                for item in &page.items {
                    assert_eq!(
                        item.cells.len(),
                        catalog::info(below).columns.len(),
                        "{below:?}"
                    );
                }
                (kind, scope) = (below, below_scope);
            }
        }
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
