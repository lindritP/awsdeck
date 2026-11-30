//! The kinds of resources awsdeck knows: their names, aliases, columns, actions and the AWS CLI call for their raw
//! JSON. Adding a kind starts here.

use crate::{
    guard::Risk,
    resource::{Action, ActionSpec, Effect, Item, Kind, Scope},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Fixed(u16),
    /// Takes what is left, shared with the other `Fill` columns.
    Fill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Column {
    pub title: &'static str,
    pub width: Width,
}

const fn column(title: &'static str, width: u16) -> Column {
    Column {
        title,
        width: Width::Fixed(width),
    }
}

const fn fill(title: &'static str) -> Column {
    Column {
        title,
        width: Width::Fill,
    }
}

#[derive(Debug)]
pub struct KindInfo {
    pub kind: Kind,
    pub service: &'static str,
    pub title: &'static str,
    /// Names for the `:` command line; the first one is the main one.
    pub aliases: &'static [&'static str],
    pub columns: &'static [Column],
    /// Shown on the start page and reachable with `:`; the others only by drilling down.
    pub top_level: bool,
    /// Seconds between automatic reloads; `None` for lists that are costly or rarely change.
    pub refresh_secs: Option<u64>,
    /// What Enter does for items that have no list below them; their details if `None`.
    pub enter: Option<Action>,
}

pub const KINDS: &[KindInfo] = &[
    KindInfo {
        kind: Kind::Ec2Instances,
        service: "EC2",
        title: "Instances",
        aliases: &["ec2", "instances", "instance", "i"],
        columns: &[
            fill("NAME"),
            column("ID", 19),
            column("STATE", 13),
            column("TYPE", 11),
            column("ZONE", 13),
            column("PUBLIC IP", 15),
            column("PRIVATE IP", 15),
            column("LAUNCHED", 12),
        ],
        top_level: true,
        refresh_secs: Some(30),
        enter: None,
    },
    KindInfo {
        kind: Kind::Ec2Volumes,
        service: "EC2",
        title: "Volumes",
        aliases: &["volumes", "volume", "ebs", "vol"],
        columns: &[
            fill("NAME"),
            column("ID", 22),
            column("SIZE", 8),
            column("TYPE", 6),
            column("STATE", 10),
            column("ATTACHED TO", 20),
            column("ZONE", 15),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::Ec2Addresses,
        service: "EC2",
        title: "Elastic IPs",
        aliases: &["eip", "eips", "addresses", "elastic-ips"],
        columns: &[
            fill("NAME"),
            column("PUBLIC IP", 16),
            column("ALLOCATION", 27),
            column("INSTANCE", 20),
            column("PRIVATE IP", 15),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::Ec2SecurityGroups,
        service: "EC2",
        title: "Security Groups",
        aliases: &["sg", "sgs", "security-groups", "securitygroups"],
        columns: &[
            fill("NAME"),
            column("ID", 21),
            column("VPC", 22),
            column("IN", 4),
            column("OUT", 4),
            fill("DESCRIPTION"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::Ec2SecurityGroupRules,
        service: "EC2",
        title: "Rules",
        aliases: &["rules"],
        columns: &[
            column("DIRECTION", 10),
            column("PROTOCOL", 9),
            column("PORTS", 12),
            fill("SOURCE / DESTINATION"),
            fill("DESCRIPTION"),
            column("ID", 22),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::Ec2Containers,
        service: "EC2",
        title: "Containers",
        aliases: &["containers"],
        columns: &[
            fill("NAME"),
            column("STATUS", 22),
            column("CPU", 7),
            column("MEMORY", 10),
            fill("IMAGE"),
        ],
        top_level: false,
        // each read is a command on the server, visible in the SSM command history
        refresh_secs: Some(60),
        enter: Some(Action::ContainerLogs),
    },
    KindInfo {
        kind: Kind::S3Buckets,
        service: "S3",
        title: "Buckets",
        aliases: &["s3", "buckets", "bucket"],
        columns: &[fill("NAME"), column("REGION", 15), column("CREATED", 12)],
        top_level: true,
        refresh_secs: None,
        enter: None,
    },
    KindInfo {
        kind: Kind::S3Objects,
        service: "S3",
        title: "Objects",
        aliases: &["objects"],
        columns: &[
            fill("NAME"),
            column("SIZE", 10),
            column("CLASS", 14),
            column("MODIFIED", 12),
        ],
        top_level: false,
        refresh_secs: None,
        enter: None,
    },
    KindInfo {
        kind: Kind::S3Versions,
        service: "S3",
        title: "Versions",
        aliases: &["versions"],
        columns: &[
            column("VERSION", 34),
            column("", 8),
            column("SIZE", 10),
            column("MODIFIED", 12),
            fill("CLASS"),
        ],
        top_level: false,
        refresh_secs: None,
        enter: None,
    },
    KindInfo {
        kind: Kind::LambdaFunctions,
        service: "Lambda",
        title: "Functions",
        aliases: &["lambda", "functions", "function", "fn"],
        columns: &[
            fill("NAME"),
            column("RUNTIME", 12),
            column("MEMORY", 8),
            column("TIMEOUT", 8),
            column("SIZE", 9),
            column("MODIFIED", 12),
            fill("DESCRIPTION"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::LambdaVersions,
        service: "Lambda",
        title: "Versions",
        aliases: &["lambda-versions"],
        columns: &[
            column("VERSION", 9),
            fill("ALIASES"),
            fill("DESCRIPTION"),
            column("SIZE", 9),
            column("MODIFIED", 12),
        ],
        top_level: false,
        refresh_secs: None,
        enter: None,
    },
    KindInfo {
        kind: Kind::LogGroups,
        service: "CloudWatch",
        title: "Log Groups",
        aliases: &["logs", "log-groups", "lg", "cloudwatch"],
        columns: &[
            fill("NAME"),
            column("STORED", 10),
            column("RETENTION", 10),
            column("CLASS", 11),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::LogStreams,
        service: "CloudWatch",
        title: "Log Streams",
        aliases: &["streams"],
        columns: &[
            fill("NAME"),
            column("LAST EVENT", 12),
            column("CREATED", 12),
        ],
        top_level: false,
        refresh_secs: Some(30),
        enter: Some(Action::Events),
    },
    KindInfo {
        kind: Kind::EcrRepositories,
        service: "ECR",
        title: "Repositories",
        aliases: &["ecr", "repositories", "repos"],
        columns: &[
            fill("NAME"),
            fill("URI"),
            column("SCAN ON PUSH", 12),
            column("TAGS", 10),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::EcrImages,
        service: "ECR",
        title: "Images",
        aliases: &["images"],
        columns: &[
            fill("TAGS"),
            column("DIGEST", 19),
            column("SIZE", 10),
            column("PUSHED", 12),
            column("LAST PULL", 12),
            fill("SCAN"),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::SsmParameters,
        service: "SSM",
        title: "Parameters",
        aliases: &["ssm", "parameters", "params", "ps"],
        columns: &[
            fill("NAME"),
            column("TYPE", 12),
            column("VERSION", 7),
            column("TIER", 9),
            column("MODIFIED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::SsmDocuments,
        service: "SSM",
        title: "Documents",
        aliases: &["documents", "docs"],
        columns: &[
            fill("NAME"),
            column("TYPE", 14),
            column("FORMAT", 7),
            column("VERSION", 7),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
    },
    KindInfo {
        kind: Kind::SsmCommands,
        service: "SSM",
        title: "Run Command",
        aliases: &["commands", "runs", "run-command"],
        columns: &[
            column("REQUESTED", 12),
            fill("DOCUMENT"),
            column("INSTANCE", 20),
            column("STATUS", 11),
            fill("COMMENT"),
        ],
        top_level: true,
        refresh_secs: Some(30),
        enter: None,
    },
];

pub fn info(kind: Kind) -> &'static KindInfo {
    KINDS
        .iter()
        .find(|info| info.kind == kind)
        .expect("every kind is in the catalogue")
}

pub fn top_level() -> impl Iterator<Item = &'static KindInfo> {
    KINDS.iter().filter(|info| info.top_level)
}

/// The kind an alias of the `:` command line means.
pub fn by_alias(alias: &str) -> Option<&'static KindInfo> {
    let alias = alias.trim().to_lowercase();
    top_level().find(|info| info.aliases.contains(&alias.as_str()))
}

/// Kinds whose aliases, service or title start with or contain `text`, best matches first.
pub fn suggestions(text: &str) -> Vec<&'static KindInfo> {
    let text = text.trim().to_lowercase();
    let mut scored: Vec<(u8, &KindInfo)> = top_level()
        .filter_map(|info| {
            let title = format!("{} {}", info.service, info.title).to_lowercase();
            let score = if text.is_empty() {
                3
            } else if info.aliases.iter().any(|alias| *alias == text) {
                0
            } else if info.aliases.iter().any(|alias| alias.starts_with(&text)) {
                1
            } else if title.contains(&text)
                || info.aliases.iter().any(|alias| alias.contains(&text))
            {
                2
            } else {
                return None;
            };
            Some((score, info))
        })
        .collect();
    scored.sort_by_key(|(score, _)| *score);
    scored.into_iter().map(|(_, info)| info).collect()
}

/// The arguments for `aws` that print the resource's raw JSON, without profile, region and output format.
pub fn raw_command(kind: Kind, scope: &Scope, item: &Item) -> Option<Vec<String>> {
    let args: Vec<&str> = match (kind, scope) {
        (Kind::Ec2Instances, _) => vec!["ec2", "describe-instances", "--instance-ids", &item.id],
        (Kind::Ec2Volumes, _) => vec!["ec2", "describe-volumes", "--volume-ids", &item.id],
        (Kind::Ec2Addresses, _) => vec!["ec2", "describe-addresses", "--allocation-ids", &item.id],
        (Kind::Ec2SecurityGroups, _) => {
            vec!["ec2", "describe-security-groups", "--group-ids", &item.id]
        }
        (Kind::Ec2SecurityGroupRules, _) => {
            vec![
                "ec2",
                "describe-security-group-rules",
                "--security-group-rule-ids",
                &item.id,
            ]
        }
        (Kind::S3Buckets, _) => vec!["s3api", "get-bucket-location", "--bucket", &item.id],
        (Kind::S3Objects, Scope::Folder { bucket, .. }) if !item.id.ends_with('/') => {
            vec![
                "s3api",
                "head-object",
                "--bucket",
                bucket,
                "--key",
                &item.id,
            ]
        }
        (Kind::S3Versions, Scope::Object { bucket, key, .. }) => vec![
            "s3api",
            "head-object",
            "--bucket",
            bucket,
            "--key",
            key,
            "--version-id",
            &item.id,
        ],
        (Kind::LambdaFunctions, _) => vec![
            "lambda",
            "get-function-configuration",
            "--function-name",
            &item.id,
        ],
        (Kind::LambdaVersions, Scope::Function(function)) => vec![
            "lambda",
            "get-function-configuration",
            "--function-name",
            function,
            "--qualifier",
            &item.id,
        ],
        (Kind::LogGroups, _) => vec![
            "logs",
            "describe-log-groups",
            "--log-group-name-prefix",
            &item.id,
        ],
        (Kind::LogStreams, Scope::LogGroup(group)) => vec![
            "logs",
            "describe-log-streams",
            "--log-group-name",
            group,
            "--log-stream-name-prefix",
            &item.id,
        ],
        (Kind::EcrRepositories, _) => vec![
            "ecr",
            "describe-repositories",
            "--repository-names",
            &item.id,
        ],
        (Kind::EcrImages, Scope::Repository(repository)) => {
            return Some(
                [
                    "ecr",
                    "describe-images",
                    "--repository-name",
                    repository,
                    "--image-ids",
                ]
                .into_iter()
                .map(ToOwned::to_owned)
                .chain([format!("imageDigest={}", item.id)])
                .collect(),
            );
        }
        // without decryption: a SecureString shows as cipher text
        (Kind::SsmParameters, _) => vec!["ssm", "get-parameter", "--name", &item.id],
        (Kind::SsmDocuments, _) => vec!["ssm", "describe-document", "--name", &item.id],
        (Kind::SsmCommands, _) => vec![
            "ssm",
            "get-command-invocation",
            "--command-id",
            &item.id,
            "--instance-id",
            item.state.as_deref()?,
        ],
        _ => return None,
    };
    Some(args.into_iter().map(ToOwned::to_owned).collect())
}

/// The region a request about `scope` has to go to; S3 buckets live in their own.
pub fn region_of<'a>(scope: &'a Scope, session_region: &'a str) -> &'a str {
    match scope {
        Scope::Folder { region, .. } | Scope::Object { region, .. } => region,
        _ => session_region,
    }
}

/// What can be done with `item`.
pub fn actions(kind: Kind, scope: &Scope, item: &Item) -> Vec<ActionSpec> {
    let state = item.state.as_deref().unwrap_or_default();
    let copy = ActionSpec::new(Action::CopyId, "copy ID", Effect::Local).key('y');
    let mut actions = match kind {
        Kind::Ec2Instances => {
            let mut actions = Vec::new();
            if state == "running" {
                actions.extend([
                    ActionSpec::new(Action::Shell, "shell", Effect::Terminal).key('s'),
                    ActionSpec::new(Action::Containers, "containers", Effect::View).key('c'),
                    ActionSpec::new(Action::Reboot, "reboot", Effect::Api).risk(Risk::Change),
                    ActionSpec::new(Action::Stop, "stop", Effect::Api).risk(Risk::Destructive),
                ]);
            }
            if state == "stopped" {
                actions
                    .push(ActionSpec::new(Action::Start, "start", Effect::Api).risk(Risk::Change));
            }
            if state != "terminated" && state != "shutting-down" {
                actions.push(
                    ActionSpec::new(Action::Terminate, "terminate", Effect::Api)
                        .risk(Risk::Destructive),
                );
            }
            actions
        }
        Kind::Ec2Volumes => {
            let mut actions = vec![
                ActionSpec::new(Action::Snapshot, "create snapshot", Effect::Api)
                    .risk(Risk::Change)
                    .field(
                        "Description",
                        format!("awsdeck snapshot of {}", item.name),
                        "",
                    ),
            ];
            if state == "available" {
                actions.push(
                    ActionSpec::new(Action::DeleteVolume, "delete", Effect::Api)
                        .risk(Risk::Destructive),
                );
            }
            actions
        }
        Kind::Ec2Addresses => {
            if state == "associated" {
                vec![
                    ActionSpec::new(Action::Disassociate, "disassociate", Effect::Api)
                        .risk(Risk::Destructive),
                ]
            } else {
                vec![
                    ActionSpec::new(Action::Release, "release", Effect::Api)
                        .risk(Risk::Destructive),
                ]
            }
        }
        Kind::Ec2SecurityGroups => vec![add_rule()],
        Kind::Ec2SecurityGroupRules => vec![
            add_rule(),
            ActionSpec::new(Action::RemoveRule, "remove rule", Effect::Api).risk(Risk::Destructive),
        ],
        Kind::Ec2Containers => vec![
            ActionSpec::new(Action::ContainerLogs, "logs", Effect::View).key('l'),
            ActionSpec::new(Action::ContainerShell, "shell", Effect::Terminal).key('s'),
        ],
        Kind::S3Buckets => vec![upload("")],
        Kind::S3Objects => {
            let prefix = match scope {
                Scope::Folder { prefix, .. } => prefix.as_str(),
                _ => "",
            };
            let mut actions = Vec::new();
            if item.id.ends_with('/') {
                actions.push(upload(&item.id));
            } else {
                actions.extend([
                    download(&item.name),
                    presigned_url(),
                    upload(prefix),
                    ActionSpec::new(Action::DeleteObject, "delete", Effect::Api)
                        .risk(Risk::Destructive),
                ]);
            }
            actions
        }
        Kind::S3Versions => {
            let mut actions = Vec::new();
            if state != "delete marker" {
                actions.push(download(&item.name));
            }
            if state != "latest" {
                actions.push(
                    ActionSpec::new(Action::RestoreVersion, "restore this version", Effect::Api)
                        .risk(Risk::Change),
                );
            }
            actions.push(
                ActionSpec::new(Action::DeleteObject, "delete this version", Effect::Api)
                    .risk(Risk::Destructive),
            );
            actions
        }
        Kind::LambdaFunctions => vec![
            invoke(),
            ActionSpec::new(Action::Events, "logs", Effect::View).key('l'),
        ],
        Kind::LambdaVersions => vec![invoke()],
        Kind::LogGroups => vec![
            ActionSpec::new(Action::Events, "events", Effect::View).key('l'),
            ActionSpec::new(
                Action::LiveTail,
                "Live Tail (billed per minute)",
                Effect::View,
            )
            .key('t'),
            ActionSpec::new(Action::SetRetention, "set retention", Effect::Api)
                .risk(Risk::Change)
                .field(
                    "Days",
                    "30",
                    "1, 3, 5, 7, 14, 30, 60, 90, 120, 150, 180, 365, 400, 545, 731, … or never",
                ),
            ActionSpec::new(Action::DeleteLogGroup, "delete", Effect::Api).risk(Risk::Destructive),
        ],
        Kind::LogStreams => vec![
            ActionSpec::new(Action::Events, "events", Effect::View).key('l'),
            ActionSpec::new(Action::DeleteLogStream, "delete", Effect::Api).risk(Risk::Destructive),
        ],
        Kind::EcrRepositories => vec![],
        Kind::EcrImages => vec![
            ActionSpec::new(Action::ScanFindings, "scan findings", Effect::Api).key('f'),
            ActionSpec::new(Action::CopyPullCommand, "copy pull command", Effect::Api).key('p'),
            ActionSpec::new(Action::DeleteImage, "delete", Effect::Api).risk(Risk::Destructive),
        ],
        Kind::SsmParameters => {
            let put =
                ActionSpec::new(Action::PutValue, "change value", Effect::Api).risk(Risk::Change);
            vec![
                ActionSpec::new(Action::ShowValue, "show value", Effect::Api).key('v'),
                ActionSpec::new(Action::CopyValue, "copy value", Effect::Api).key('c'),
                if state == "SecureString" {
                    put.secret_field(
                        "New value",
                        "hidden while typed; the type stays SecureString",
                    )
                } else {
                    put.field("New value", "", "")
                },
                ActionSpec::new(Action::DeleteParameter, "delete", Effect::Api)
                    .risk(Risk::Destructive),
            ]
        }
        Kind::SsmDocuments => vec![
            ActionSpec::new(Action::RunDocument, "run", Effect::Api)
                .key('x')
                .risk(Risk::Change)
                .field("Instance IDs", "", "one or more, separated by commas")
                .field("Parameters", "", "Name=value; Other=value")
                .field("Comment", "awsdeck", ""),
        ],
        Kind::SsmCommands => vec![],
    };
    actions.push(copy);
    actions
}

fn invoke() -> ActionSpec {
    ActionSpec::new(Action::Invoke, "invoke", Effect::Api)
        .key('i')
        .risk(Risk::Change)
        .field("Payload", "{}", "JSON; the function runs for real")
}

fn add_rule() -> ActionSpec {
    ActionSpec::new(Action::AddRule, "add rule", Effect::Api)
        .risk(Risk::Change)
        .field("Direction", "in", "in or out")
        .field("Protocol", "tcp", "tcp, udp, icmp or all")
        .field("Ports", "443", "one port, a range like 8000-8100, or all")
        .field(
            "Source / destination",
            "0.0.0.0/0",
            "a CIDR (IPv4 or IPv6) or a security group ID",
        )
        .field("Description", "", "optional")
}

fn upload(default_key: &str) -> ActionSpec {
    ActionSpec::new(Action::Upload, "upload", Effect::Api)
        .key('U')
        .risk(Risk::Change)
        .field("File", "", "path of the file on this computer")
        .field(
            "Key",
            default_key,
            "the object's key; ending with / keeps the file name",
        )
}

fn download(name: &str) -> ActionSpec {
    ActionSpec::new(Action::Download, "download", Effect::Api)
        .key('D')
        .field("Save as", format!("~/Downloads/{name}"), "")
}

fn presigned_url() -> ActionSpec {
    ActionSpec::new(Action::PresignedUrl, "presigned URL", Effect::Api)
        .key('p')
        .field("Valid for (hours)", "1", "at most 168")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_in_the_catalogue_once() {
        for info in KINDS {
            assert_eq!(
                KINDS.iter().filter(|other| other.kind == info.kind).count(),
                1
            );
            assert!(!info.columns.is_empty());
        }
    }

    #[test]
    fn aliases_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for alias in top_level().flat_map(|info| info.aliases) {
            assert!(seen.insert(*alias), "{alias} twice");
        }
    }

    #[test]
    fn suggestions_put_exact_and_prefix_matches_first() {
        let kinds = |text| {
            suggestions(text)
                .iter()
                .map(|info| info.kind)
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds("sg"), [Kind::Ec2SecurityGroups]);
        assert_eq!(kinds("vol")[0], Kind::Ec2Volumes);
        assert_eq!(kinds("s3"), [Kind::S3Buckets]);
        assert_eq!(kinds("ec2")[0], Kind::Ec2Instances);
        assert!(
            kinds("ec2").contains(&Kind::Ec2Volumes),
            "matches the service name too"
        );
        assert_eq!(kinds("").len(), top_level().count());
        assert!(kinds("rds").is_empty());
        assert_eq!(kinds("logs")[0], Kind::LogGroups);
        assert_eq!(kinds("lambda")[0], Kind::LambdaFunctions);
        assert_eq!(
            by_alias(" EIP ").map(|info| info.kind),
            Some(Kind::Ec2Addresses)
        );
    }

    #[test]
    fn instance_actions_depend_on_the_state() {
        let instance = |state: &str| Item::new("i-1", "web", vec![]).state(state);
        let names = |state| {
            actions(Kind::Ec2Instances, &Scope::Region, &instance(state))
                .iter()
                .map(|spec| spec.action)
                .collect::<Vec<_>>()
        };
        assert!(names("running").contains(&Action::Stop));
        assert!(!names("running").contains(&Action::Start));
        assert!(names("stopped").contains(&Action::Start));
        assert!(!names("stopped").contains(&Action::Shell));
        assert_eq!(names("terminated"), [Action::CopyId]);
    }

    #[test]
    fn dangerous_actions_have_a_risk() {
        let instance = Item::new("i-1", "web", vec![]).state("running");
        for spec in actions(Kind::Ec2Instances, &Scope::Region, &instance) {
            let dangerous = matches!(
                spec.action,
                Action::Stop | Action::Terminate | Action::Reboot
            );
            assert_eq!(dangerous, spec.risk.is_some(), "{:?}", spec.action);
        }
    }

    #[test]
    fn raw_json_of_objects_but_not_of_folders() {
        let scope = Scope::Folder {
            bucket: "b".into(),
            region: "eu-west-1".into(),
            prefix: "docs/".into(),
        };
        let file = Item::new("docs/a.pdf", "a.pdf", vec![]);
        assert_eq!(
            raw_command(Kind::S3Objects, &scope, &file).unwrap(),
            [
                "s3api",
                "head-object",
                "--bucket",
                "b",
                "--key",
                "docs/a.pdf"
            ]
        );
        assert_eq!(
            raw_command(Kind::S3Objects, &scope, &Item::new("docs/x/", "x/", vec![])),
            None
        );
        assert_eq!(region_of(&scope, "eu-central-1"), "eu-west-1");
    }
}
