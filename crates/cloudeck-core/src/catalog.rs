//! The kinds of resources cloudeck knows: their names, aliases, columns, actions and the AWS CLI call for their raw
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
    /// Every request costs money (Cost Explorer: 1 cent): not counted on the start page, never reloaded on its own,
    /// and cached on disk.
    pub paid: bool,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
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
        paid: false,
    },
    KindInfo {
        kind: Kind::IamUsers,
        service: "IAM",
        title: "Users",
        aliases: &["iam", "users", "user"],
        columns: &[
            fill("NAME"),
            column("ID", 22),
            column("PASSWORD USED", 13),
            column("CREATED", 12),
            fill("ARN"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::IamRoles,
        service: "IAM",
        title: "Roles",
        aliases: &["roles", "role"],
        columns: &[
            fill("NAME"),
            column("PATH", 24),
            column("MAX SESSION", 11),
            column("CREATED", 12),
            fill("DESCRIPTION"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::IamPolicies,
        service: "IAM",
        title: "Policies",
        aliases: &["policies", "policy"],
        columns: &[
            fill("NAME"),
            column("ATTACHED", 8),
            column("VERSION", 7),
            column("UPDATED", 12),
            fill("ARN"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: Some(Action::ShowDocument),
        paid: false,
    },
    KindInfo {
        kind: Kind::IamAttachedPolicies,
        service: "IAM",
        title: "Policies",
        aliases: &["attached-policies"],
        columns: &[fill("NAME"), column("TYPE", 11), fill("ARN")],
        top_level: false,
        refresh_secs: Some(60),
        enter: Some(Action::ShowDocument),
        paid: false,
    },
    KindInfo {
        kind: Kind::IamAccessKeys,
        service: "IAM",
        title: "Access Keys",
        aliases: &["access-keys"],
        columns: &[
            column("ACCESS KEY ID", 22),
            column("STATUS", 9),
            column("CREATED", 12),
            column("LAST USED", 12),
            fill("SERVICE"),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::RdsInstances,
        service: "RDS",
        title: "Databases",
        aliases: &["rds", "databases", "database", "db"],
        columns: &[
            fill("NAME"),
            column("ENGINE", 18),
            column("CLASS", 15),
            column("STATUS", 12),
            column("STORAGE", 8),
            column("ZONE", 14),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(30),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::RdsSnapshots,
        service: "RDS",
        title: "Snapshots",
        aliases: &["db-snapshots"],
        columns: &[
            fill("NAME"),
            column("TYPE", 9),
            column("STATUS", 10),
            column("SIZE", 8),
            column("CREATED", 12),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::EcsClusters,
        service: "ECS",
        title: "Clusters",
        aliases: &["ecs", "clusters", "cluster"],
        columns: &[
            fill("NAME"),
            column("STATUS", 9),
            column("SERVICES", 8),
            column("RUNNING", 8),
            column("PENDING", 8),
            column("INSTANCES", 9),
        ],
        top_level: true,
        refresh_secs: Some(30),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::EcsServices,
        service: "ECS",
        title: "Services",
        aliases: &["ecs-services"],
        columns: &[
            fill("NAME"),
            column("STATUS", 9),
            column("TASKS", 7),
            column("ROLLOUT", 12),
            column("LAUNCH", 8),
            fill("TASK DEFINITION"),
        ],
        top_level: false,
        refresh_secs: Some(15),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::EcsTasks,
        service: "ECS",
        title: "Tasks",
        aliases: &["tasks"],
        columns: &[
            column("TASK", 32),
            column("STATUS", 13),
            column("HEALTH", 9),
            fill("TASK DEFINITION"),
            column("STARTED", 12),
            fill("STOPPED BECAUSE"),
        ],
        top_level: false,
        refresh_secs: Some(15),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::Route53Zones,
        service: "Route 53",
        title: "Hosted Zones",
        aliases: &["route53", "r53", "zones", "dns"],
        columns: &[
            fill("NAME"),
            column("TYPE", 8),
            column("RECORDS", 8),
            column("ID", 22),
            fill("COMMENT"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::Route53Records,
        service: "Route 53",
        title: "Records",
        aliases: &["records"],
        columns: &[
            fill("NAME"),
            column("TYPE", 6),
            column("TTL", 7),
            fill("VALUE"),
            column("ROUTING", 14),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::BackupVaults,
        service: "Backup",
        title: "Vaults",
        aliases: &["backup", "vaults", "vault"],
        columns: &[
            fill("NAME"),
            column("RECOVERY POINTS", 15),
            column("LOCKED", 6),
            column("CREATED", 12),
            fill("ENCRYPTION KEY"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::BackupRecoveryPoints,
        service: "Backup",
        title: "Recovery Points",
        aliases: &["recovery-points"],
        columns: &[
            fill("RESOURCE"),
            column("TYPE", 10),
            column("STATUS", 10),
            column("SIZE", 9),
            column("CREATED", 12),
            column("DELETED", 12),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::BackupJobs,
        service: "Backup",
        title: "Jobs",
        aliases: &["backup-jobs", "jobs"],
        columns: &[
            column("CREATED", 12),
            fill("RESOURCE"),
            column("TYPE", 10),
            column("STATE", 10),
            column("SIZE", 9),
            column("VAULT", 20),
            fill("MESSAGE"),
        ],
        top_level: true,
        refresh_secs: Some(30),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::DynamoTables,
        service: "DynamoDB",
        title: "Tables",
        aliases: &["dynamodb", "ddb", "dynamo", "tables"],
        columns: &[
            fill("NAME"),
            column("STATUS", 10),
            column("ITEMS", 10),
            column("SIZE", 9),
            column("BILLING", 12),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::DynamoItems,
        service: "DynamoDB",
        title: "Items",
        aliases: &["items"],
        columns: &[fill("KEY"), column("ATTRIBUTES", 10), fill("PREVIEW")],
        top_level: false,
        refresh_secs: None,
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::SqsQueues,
        service: "SQS",
        title: "Queues",
        aliases: &["sqs", "queues", "queue"],
        columns: &[
            fill("NAME"),
            column("TYPE", 8),
            column("MESSAGES", 8),
            column("IN FLIGHT", 9),
            column("DELAYED", 7),
            fill("DEAD-LETTER QUEUE"),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(30),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::SnsTopics,
        service: "SNS",
        title: "Topics",
        aliases: &["sns", "topics", "topic"],
        columns: &[
            fill("NAME"),
            column("TYPE", 8),
            column("CONFIRMED", 9),
            column("PENDING", 7),
            fill("DISPLAY NAME"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::SnsSubscriptions,
        service: "SNS",
        title: "Subscriptions",
        aliases: &["subscriptions"],
        columns: &[
            column("PROTOCOL", 10),
            fill("ENDPOINT"),
            column("STATUS", 12),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::EksClusters,
        service: "EKS",
        title: "Clusters",
        aliases: &["eks", "kubernetes", "k8s"],
        columns: &[
            fill("NAME"),
            column("VERSION", 7),
            column("STATUS", 10),
            column("ENDPOINT", 16),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::EksNodeGroups,
        service: "EKS",
        title: "Node Groups",
        aliases: &["node-groups", "nodegroups"],
        columns: &[
            fill("NAME"),
            column("STATUS", 12),
            fill("INSTANCE TYPES"),
            column("NODES", 12),
            column("CAPACITY", 9),
            column("VERSION", 7),
        ],
        top_level: false,
        refresh_secs: Some(30),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::LoadBalancers,
        service: "ELB",
        title: "Load Balancers",
        aliases: &["elb", "alb", "nlb", "lb", "load-balancers"],
        columns: &[
            fill("NAME"),
            column("TYPE", 11),
            column("SCHEME", 15),
            column("STATE", 12),
            fill("DNS NAME"),
            column("CREATED", 12),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::TargetGroups,
        service: "ELB",
        title: "Target Groups",
        aliases: &["target-groups", "tg"],
        columns: &[
            fill("NAME"),
            column("PROTOCOL", 10),
            column("TARGET TYPE", 11),
            column("HEALTHY", 8),
            fill("HEALTH CHECK"),
        ],
        top_level: false,
        refresh_secs: Some(30),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::Targets,
        service: "ELB",
        title: "Targets",
        aliases: &["targets"],
        columns: &[
            fill("TARGET"),
            column("PORT", 6),
            column("ZONE", 14),
            column("HEALTH", 12),
            fill("REASON"),
        ],
        top_level: false,
        refresh_secs: Some(15),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::Secrets,
        service: "Secrets Manager",
        title: "Secrets",
        aliases: &["secrets", "secretsmanager", "sm"],
        columns: &[
            fill("NAME"),
            column("ROTATION", 8),
            column("CHANGED", 12),
            column("ACCESSED", 12),
            fill("DESCRIPTION"),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::Distributions,
        service: "CloudFront",
        title: "Distributions",
        aliases: &["cloudfront", "cf", "distributions"],
        columns: &[
            column("ID", 15),
            fill("ALIASES"),
            fill("DOMAIN"),
            fill("ORIGINS"),
            column("STATUS", 11),
            column("ENABLED", 7),
        ],
        top_level: true,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::Invalidations,
        service: "CloudFront",
        title: "Invalidations",
        aliases: &["invalidations"],
        columns: &[
            column("ID", 30),
            column("STATUS", 11),
            column("CREATED", 12),
        ],
        top_level: false,
        refresh_secs: Some(30),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::CostMonths,
        service: "Costs",
        title: "by Month",
        aliases: &["costs", "cost", "ce", "billing"],
        columns: &[
            column("MONTH", 16),
            column("COST", 13),
            column("CHANGE", 8),
            fill(""),
        ],
        top_level: true,
        refresh_secs: None,
        enter: None,
        paid: true,
    },
    KindInfo {
        kind: Kind::CostServices,
        service: "Costs",
        title: "by Service",
        aliases: &["cost-services", "costs-by-service"],
        columns: &[
            fill("SERVICE"),
            column("COST", 13),
            column("SHARE", 6),
            column("MONTH BEFORE", 13),
            column("CHANGE", 8),
        ],
        top_level: true,
        refresh_secs: None,
        enter: None,
        paid: true,
    },
    KindInfo {
        kind: Kind::CostTags,
        service: "Costs",
        title: "by Tag",
        aliases: &["cost-tags", "costs-by-tag"],
        columns: &[fill("TAG"), column("TYPE", 12), column("LAST USED", 12)],
        top_level: true,
        refresh_secs: None,
        enter: None,
        paid: true,
    },
    KindInfo {
        kind: Kind::CostTagValues,
        service: "Costs",
        title: "by Tag Value",
        aliases: &["cost-tag-values"],
        columns: &[
            fill("VALUE"),
            column("COST", 13),
            column("SHARE", 6),
            column("MONTH BEFORE", 13),
            column("CHANGE", 8),
        ],
        top_level: false,
        refresh_secs: None,
        enter: None,
        paid: true,
    },
    KindInfo {
        kind: Kind::TagKeys,
        service: "Tag",
        title: "Keys",
        aliases: &["tag", "tags"],
        columns: &[fill("KEY")],
        top_level: true,
        refresh_secs: Some(300),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::TagValues,
        service: "Tag",
        title: "Values",
        aliases: &["tag-values"],
        columns: &[fill("VALUE")],
        top_level: false,
        refresh_secs: Some(300),
        enter: None,
        paid: false,
    },
    KindInfo {
        kind: Kind::TaggedResources,
        service: "Tag",
        title: "Resources",
        aliases: &["tagged"],
        columns: &[
            fill("NAME"),
            column("SERVICE", 10),
            column("TYPE", 18),
            column("VALUE", 16),
            fill("ARN"),
        ],
        top_level: false,
        refresh_secs: Some(60),
        enter: None,
        paid: false,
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

/// One of a kind: `Policies` → `Policy`, `Hosted Zones` → `Hosted Zone`.
pub fn singular(title: &str) -> String {
    if let Some(stem) = title.strip_suffix("ies") {
        format!("{stem}y")
    } else {
        title.strip_suffix('s').unwrap_or(title).to_owned()
    }
}

/// What an empty list says.
pub fn nothing_here(kind: Kind, scope: &Scope) -> String {
    match (kind, scope) {
        (Kind::CostServices, Scope::Tag { key, .. }) => format!(
            "no costs here: costs per tag need {key} activated as a cost allocation tag in the Billing console"
        ),
        (Kind::TaggedResources, _) => "no resources with this tag in this region".into(),
        _ => match kind {
        Kind::CostTags => {
            "no active cost allocation tags: activate them in the Billing console under Cost allocation tags"
                .into()
        }
            Kind::CostMonths | Kind::CostServices | Kind::CostTagValues => "no costs here".into(),
            _ => format!("no {} here", info(kind).title.to_lowercase()),
        },
    }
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
        (Kind::IamUsers, _) => vec!["iam", "get-user", "--user-name", &item.id],
        (Kind::IamRoles, _) => vec!["iam", "get-role", "--role-name", &item.id],
        (Kind::IamPolicies, _) => vec!["iam", "get-policy", "--policy-arn", &item.id],
        (Kind::IamAttachedPolicies, Scope::IamUser(user))
            if item.state.as_deref() == Some("inline") =>
        {
            vec![
                "iam",
                "get-user-policy",
                "--user-name",
                user,
                "--policy-name",
                &item.id,
            ]
        }
        (Kind::IamAttachedPolicies, Scope::IamRole(role))
            if item.state.as_deref() == Some("inline") =>
        {
            vec![
                "iam",
                "get-role-policy",
                "--role-name",
                role,
                "--policy-name",
                &item.id,
            ]
        }
        (Kind::IamAttachedPolicies, _) => vec!["iam", "get-policy", "--policy-arn", &item.id],
        (Kind::IamAccessKeys, _) => vec![
            "iam",
            "get-access-key-last-used",
            "--access-key-id",
            &item.id,
        ],
        (Kind::RdsInstances, _) => vec![
            "rds",
            "describe-db-instances",
            "--db-instance-identifier",
            &item.id,
        ],
        (Kind::RdsSnapshots, _) => vec![
            "rds",
            "describe-db-snapshots",
            "--db-snapshot-identifier",
            &item.id,
        ],
        (Kind::EcsClusters, _) => vec![
            "ecs",
            "describe-clusters",
            "--include",
            "SETTINGS",
            "STATISTICS",
            "TAGS",
            "--clusters",
            &item.id,
        ],
        (Kind::EcsServices, Scope::Cluster(cluster)) => vec![
            "ecs",
            "describe-services",
            "--cluster",
            cluster,
            "--services",
            &item.id,
        ],
        (Kind::EcsTasks, Scope::Service { cluster, .. }) => vec![
            "ecs",
            "describe-tasks",
            "--cluster",
            cluster,
            "--tasks",
            &item.id,
        ],
        (Kind::Route53Zones, _) => vec!["route53", "get-hosted-zone", "--id", &item.id],
        (Kind::Route53Records, Scope::Zone(zone)) => {
            let record = RecordId::parse(&item.id);
            let mut args = vec![
                "route53",
                "list-resource-record-sets",
                "--hosted-zone-id",
                zone,
                "--start-record-name",
                record.name,
                "--start-record-type",
                record.kind,
                "--max-items",
                "1",
            ];
            if let Some(set) = record.set {
                args.extend(["--start-record-identifier", set]);
            }
            args
        }
        (Kind::BackupVaults, _) => vec![
            "backup",
            "describe-backup-vault",
            "--backup-vault-name",
            &item.id,
        ],
        (Kind::BackupRecoveryPoints, Scope::Vault(vault)) => vec![
            "backup",
            "describe-recovery-point",
            "--backup-vault-name",
            vault,
            "--recovery-point-arn",
            &item.id,
        ],
        (Kind::BackupJobs, _) => vec!["backup", "describe-backup-job", "--backup-job-id", &item.id],
        (Kind::DynamoTables, _) => vec!["dynamodb", "describe-table", "--table-name", &item.id],
        // the ID is the item's key in DynamoDB JSON
        (Kind::DynamoItems, Scope::Table(table)) => vec![
            "dynamodb",
            "get-item",
            "--table-name",
            table,
            "--key",
            &item.id,
        ],
        (Kind::SqsQueues, _) => vec![
            "sqs",
            "get-queue-attributes",
            "--attribute-names",
            "All",
            "--queue-url",
            &item.id,
        ],
        (Kind::SnsTopics, _) => vec!["sns", "get-topic-attributes", "--topic-arn", &item.id],
        // a pending subscription has no ARN yet
        (Kind::SnsSubscriptions, _) if item.id.starts_with("arn:") => vec![
            "sns",
            "get-subscription-attributes",
            "--subscription-arn",
            &item.id,
        ],
        (Kind::EksClusters, _) => vec!["eks", "describe-cluster", "--name", &item.id],
        (Kind::EksNodeGroups, Scope::EksCluster(cluster)) => vec![
            "eks",
            "describe-nodegroup",
            "--cluster-name",
            cluster,
            "--nodegroup-name",
            &item.id,
        ],
        (Kind::LoadBalancers, _) => vec![
            "elbv2",
            "describe-load-balancers",
            "--load-balancer-arns",
            &item.id,
        ],
        (Kind::TargetGroups, _) => vec![
            "elbv2",
            "describe-target-groups",
            "--target-group-arns",
            &item.id,
        ],
        (Kind::Targets, Scope::TargetGroup(group)) => {
            // `i-0abc:80` → `Id=i-0abc,Port=80`
            let target = match item.id.rsplit_once(':') {
                Some((id, port)) => format!("Id={id},Port={port}"),
                None => format!("Id={}", item.id),
            };
            return Some(
                [
                    "elbv2",
                    "describe-target-health",
                    "--target-group-arn",
                    group,
                    "--targets",
                    &target,
                ]
                .map(ToOwned::to_owned)
                .to_vec(),
            );
        }
        (Kind::Secrets, _) => vec!["secretsmanager", "describe-secret", "--secret-id", &item.id],
        (Kind::Distributions, _) => vec!["cloudfront", "get-distribution", "--id", &item.id],
        (Kind::Invalidations, Scope::Distribution(distribution)) => vec![
            "cloudfront",
            "get-invalidation",
            "--distribution-id",
            distribution,
            "--id",
            &item.id,
        ],
        (Kind::TaggedResources, _) => vec![
            "resourcegroupstaggingapi",
            "get-resources",
            "--resource-arn-list",
            &item.id,
        ],
        // every Cost Explorer request costs a cent: no raw JSON on a keypress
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
                        format!("cloudeck snapshot of {}", item.name),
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
                .field("Comment", "cloudeck", ""),
        ],
        Kind::SsmCommands => vec![],
        Kind::IamUsers => vec![
            attach_policy(),
            ActionSpec::new(Action::AccessKeys, "access keys", Effect::View).key('K'),
        ],
        Kind::IamRoles => vec![attach_policy()],
        Kind::IamPolicies => vec![show_document()],
        Kind::IamAttachedPolicies => {
            let mut actions = vec![show_document(), attach_policy()];
            if state != "inline" {
                actions.push(
                    ActionSpec::new(Action::DetachPolicy, "detach", Effect::Api)
                        .risk(Risk::Destructive),
                );
            }
            actions
        }
        Kind::IamAccessKeys => vec![
            if state == "Active" {
                ActionSpec::new(Action::DeactivateKey, "deactivate", Effect::Api)
                    .risk(Risk::Destructive)
            } else {
                ActionSpec::new(Action::ActivateKey, "activate", Effect::Api).risk(Risk::Change)
            },
            ActionSpec::new(Action::DeleteKey, "delete", Effect::Api).risk(Risk::Destructive),
        ],
        Kind::RdsInstances => match state {
            "available" => vec![
                ActionSpec::new(Action::Snapshot, "create snapshot", Effect::Api)
                    .risk(Risk::Change)
                    .field(
                        "Snapshot name",
                        "",
                        "empty for <database>-cloudeck-<date>-<time>",
                    ),
                ActionSpec::new(Action::Reboot, "reboot", Effect::Api).risk(Risk::Change),
                ActionSpec::new(
                    Action::Stop,
                    "stop (AWS starts it again after 7 days)",
                    Effect::Api,
                )
                .risk(Risk::Destructive),
            ],
            "stopped" => {
                vec![ActionSpec::new(Action::Start, "start", Effect::Api).risk(Risk::Change)]
            }
            _ => vec![],
        },
        Kind::RdsSnapshots => vec![],
        Kind::EcsClusters => vec![],
        Kind::EcsServices => {
            let mut actions = logs(item);
            actions.extend([
                ActionSpec::new(Action::ForceDeployment, "force new deployment", Effect::Api)
                    .risk(Risk::Change),
                ActionSpec::new(Action::SetDesiredCount, "change desired count", Effect::Api)
                    .risk(Risk::Change)
                    .field("Desired count", state, "0 stops every task"),
            ]);
            actions
        }
        Kind::EcsTasks => {
            let mut actions = logs(item);
            if state == "RUNNING" {
                if item.shell.is_some() {
                    actions
                        .push(ActionSpec::new(Action::Shell, "shell", Effect::Terminal).key('s'));
                }
                actions.push(
                    ActionSpec::new(Action::StopTask, "stop", Effect::Api).risk(Risk::Destructive),
                );
            }
            actions
        }
        Kind::Route53Zones => vec![create_record(&item.name)],
        Kind::Route53Records => {
            let mut actions = vec![create_record("")];
            if state == "simple" {
                let cell = |index: usize| {
                    item.cells
                        .get(index)
                        .map(|cell| cell.text.clone())
                        .unwrap_or_default()
                };
                actions.push(
                    ActionSpec::new(Action::ChangeRecord, "change", Effect::Api)
                        .risk(Risk::Change)
                        .field("TTL", cell(2), "seconds")
                        .field("Values", cell(3), RECORD_VALUES),
                );
            }
            if state != "apex" {
                actions.push(
                    ActionSpec::new(Action::DeleteRecord, "delete", Effect::Api)
                        .risk(Risk::Destructive),
                );
            }
            actions
        }
        Kind::BackupVaults => vec![],
        Kind::BackupRecoveryPoints | Kind::BackupJobs => {
            vec![ActionSpec::new(Action::BackupNow, "back up now", Effect::Api).risk(Risk::Change)]
        }
        Kind::DynamoTables => vec![],
        Kind::DynamoItems => {
            vec![ActionSpec::new(Action::DeleteItem, "delete", Effect::Api).risk(Risk::Destructive)]
        }
        Kind::SqsQueues => {
            let mut send = ActionSpec::new(Action::SendMessage, "send message", Effect::Api)
                .risk(Risk::Change)
                .field("Body", "", "");
            if state == "FIFO" {
                send = send.field("Message group", "cloudeck", "FIFO queues order per group");
            }
            vec![
                send,
                ActionSpec::new(
                    Action::PurgeQueue,
                    "purge: delete every message",
                    Effect::Api,
                )
                .risk(Risk::Destructive),
            ]
        }
        Kind::SnsTopics => vec![
            ActionSpec::new(Action::Publish, "publish", Effect::Api)
                .risk(Risk::Change)
                .field("Subject", "", "optional; e-mail subscribers see it")
                .field("Message", "", ""),
        ],
        Kind::SnsSubscriptions if state != "pending" => vec![
            ActionSpec::new(Action::Unsubscribe, "unsubscribe", Effect::Api)
                .risk(Risk::Destructive),
        ],
        Kind::SnsSubscriptions => vec![],
        // changes ~/.kube/config, nothing in AWS
        Kind::EksClusters => vec![
            ActionSpec::new(Action::UpdateKubeconfig, "add to kubeconfig", Effect::Api).key('k'),
        ],
        Kind::EksNodeGroups => vec![
            ActionSpec::new(Action::SetDesiredCount, "change desired size", Effect::Api)
                .risk(Risk::Change)
                .field(
                    "Desired size",
                    state,
                    "between the group's minimum and maximum",
                ),
        ],
        Kind::LoadBalancers | Kind::TargetGroups | Kind::Targets => vec![],
        Kind::Secrets => {
            let mut actions = vec![
                ActionSpec::new(Action::ShowValue, "show value", Effect::Api).key('v'),
                ActionSpec::new(Action::CopyValue, "copy value", Effect::Api).key('c'),
                ActionSpec::new(Action::PutValue, "change value", Effect::Api)
                    .risk(Risk::Change)
                    .secret_field(
                        "New value",
                        "hidden while typed; becomes the current version",
                    ),
            ];
            if state == "rotating" {
                actions.push(
                    ActionSpec::new(Action::RotateSecret, "rotate now", Effect::Api)
                        .risk(Risk::Change),
                );
            }
            actions
        }
        Kind::Distributions => vec![
            ActionSpec::new(Action::CreateInvalidation, "invalidate", Effect::Api)
                .key('i')
                .risk(Risk::Change)
                .field(
                    "Paths",
                    "/*",
                    "separated by spaces; 1,000 paths a month are free",
                ),
        ],
        Kind::Invalidations => vec![],
        Kind::CostMonths | Kind::CostServices | Kind::CostTags | Kind::CostTagValues => vec![],
        Kind::TagKeys | Kind::TagValues | Kind::TaggedResources => vec![
            ActionSpec::new(Action::Costs, "costs (Cost Explorer, 1 ¢)", Effect::View).key('$'),
        ],
    };
    actions.push(copy);
    actions
}

const RECORD_VALUES: &str = "separated by commas; quote TXT values: \"v=spf1 -all\"";

/// The ID of a Route 53 record: its name, type and, for weighted or other routing, its set identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordId<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub set: Option<&'a str>,
}

impl<'a> RecordId<'a> {
    pub fn format(name: &str, kind: &str, set: Option<&str>) -> String {
        match set {
            Some(set) => format!("{name} {kind} {set}"),
            None => format!("{name} {kind}"),
        }
    }

    pub fn parse(id: &'a str) -> Self {
        let mut parts = id.splitn(3, ' ');
        Self {
            name: parts.next().unwrap_or_default(),
            kind: parts.next().unwrap_or_default(),
            set: parts.next(),
        }
    }
}

fn logs(item: &Item) -> Vec<ActionSpec> {
    match item.logs {
        Some(_) => vec![ActionSpec::new(Action::Events, "logs", Effect::View).key('l')],
        None => vec![],
    }
}

fn show_document() -> ActionSpec {
    ActionSpec::new(Action::ShowDocument, "show document", Effect::Api).key('v')
}

fn attach_policy() -> ActionSpec {
    ActionSpec::new(Action::AttachPolicy, "attach policy", Effect::Api)
        .risk(Risk::Change)
        .field(
            "Policy ARN",
            "",
            "e.g. arn:aws:iam::aws:policy/ReadOnlyAccess",
        )
}

fn create_record(zone: &str) -> ActionSpec {
    ActionSpec::new(Action::CreateRecord, "create record", Effect::Api)
        .key('n')
        .risk(Risk::Change)
        .field("Name", zone, "the full name, e.g. www.example.com")
        .field("Type", "A", "A, AAAA, CNAME, TXT, MX, …")
        .field("TTL", "300", "seconds")
        .field("Values", "", RECORD_VALUES)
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
        assert!(kinds("nothing").is_empty());
        assert_eq!(kinds("rds"), [Kind::RdsInstances]);
        assert_eq!(kinds("dns"), [Kind::Route53Zones]);
        assert_eq!(kinds("cost")[0], Kind::CostMonths);
        assert_eq!(kinds("iam")[0], Kind::IamUsers);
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
    fn paid_lists_are_never_reloaded_on_their_own_and_have_no_raw_json() {
        for info in KINDS.iter().filter(|info| info.paid) {
            assert_eq!(info.refresh_secs, None, "{:?}", info.kind);
            let item = Item::new("2026-11", "Nov 2026", vec![]);
            assert_eq!(raw_command(info.kind, &Scope::Region, &item), None);
        }
    }

    #[test]
    fn secret_values_are_typed_hidden_and_rotation_needs_a_function() {
        let secret = |state: &str| Item::new("arn", "shop/db-password", vec![]).state(state);
        let rotating = actions(Kind::Secrets, &Scope::Region, &secret("rotating"));
        let change = rotating
            .iter()
            .find(|spec| spec.action == Action::PutValue)
            .unwrap();
        assert!(change.fields[0].secret);
        assert!(
            rotating
                .iter()
                .any(|spec| spec.action == Action::RotateSecret)
        );
        let plain = actions(Kind::Secrets, &Scope::Region, &secret(""));
        assert!(plain.iter().all(|spec| spec.action != Action::RotateSecret));
        let queue = Item::new("url", "shop-orders.fifo", vec![]).state("FIFO");
        let send = actions(Kind::SqsQueues, &Scope::Region, &queue);
        assert_eq!(send[0].fields.len(), 2, "FIFO queues need a message group");
    }

    #[test]
    fn actions_follow_the_state() {
        let names = |kind, state: &str| {
            let item = Item::new("x", "x", vec![]).state(state);
            actions(kind, &Scope::Region, &item)
                .iter()
                .map(|spec| spec.action)
                .collect::<Vec<_>>()
        };
        assert!(names(Kind::RdsInstances, "available").contains(&Action::Stop));
        assert_eq!(
            names(Kind::RdsInstances, "stopped"),
            [Action::Start, Action::CopyId]
        );
        assert_eq!(names(Kind::RdsInstances, "modifying"), [Action::CopyId]);
        assert!(names(Kind::IamAccessKeys, "Active").contains(&Action::DeactivateKey));
        assert!(names(Kind::IamAccessKeys, "Inactive").contains(&Action::ActivateKey));
        assert!(!names(Kind::IamAttachedPolicies, "inline").contains(&Action::DetachPolicy));
        assert!(names(Kind::Route53Records, "simple").contains(&Action::ChangeRecord));
        assert!(!names(Kind::Route53Records, "alias").contains(&Action::ChangeRecord));
        assert!(!names(Kind::Route53Records, "apex").contains(&Action::DeleteRecord));
        assert!(!names(Kind::EcsTasks, "STOPPED").contains(&Action::StopTask));
    }

    #[test]
    fn tasks_have_logs_and_a_shell_only_where_known() {
        let task = Item::new("arn", "t", vec![]).state("RUNNING");
        let names = |item: &Item| {
            actions(Kind::EcsTasks, &Scope::Region, item)
                .iter()
                .map(|spec| spec.action)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&task), [Action::StopTask, Action::CopyId]);
        let task = task
            .logs(crate::model::LogSource::CloudWatch {
                group: "/ecs/api".into(),
                stream: None,
            })
            .shell(crate::model::Shell::Task {
                cluster: "c".into(),
                task: "arn".into(),
                container: "api".into(),
            });
        assert_eq!(
            names(&task),
            [
                Action::Events,
                Action::Shell,
                Action::StopTask,
                Action::CopyId
            ]
        );
    }

    #[test]
    fn every_change_to_aws_has_a_risk() {
        let changes = [
            Action::AttachPolicy,
            Action::DetachPolicy,
            Action::ActivateKey,
            Action::DeactivateKey,
            Action::DeleteKey,
            Action::Start,
            Action::Stop,
            Action::Reboot,
            Action::Snapshot,
            Action::ForceDeployment,
            Action::SetDesiredCount,
            Action::StopTask,
            Action::CreateRecord,
            Action::ChangeRecord,
            Action::DeleteRecord,
            Action::BackupNow,
        ];
        for info in KINDS {
            for state in [
                "available",
                "stopped",
                "Active",
                "Inactive",
                "simple",
                "RUNNING",
                "",
            ] {
                let item = Item::new("x", "x", vec![]).state(state);
                for spec in actions(info.kind, &Scope::Region, &item) {
                    if changes.contains(&spec.action) {
                        assert!(spec.risk.is_some(), "{:?} {:?}", info.kind, spec.action);
                    }
                }
            }
        }
    }

    #[test]
    fn singular_titles() {
        assert_eq!(singular("Policies"), "Policy");
        assert_eq!(singular("Hosted Zones"), "Hosted Zone");
        assert_eq!(singular("by Month"), "by Month");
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
