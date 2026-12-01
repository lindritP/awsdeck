//! EKS: clusters and their node groups; scale a node group. Adding a cluster to the kubeconfig runs the AWS CLI
//! and lives in the backend, which knows the profile.

use aws_sdk_eks::{Client, types::NodegroupScalingConfig};
use jiff::Timestamp;

use super::{each, input, tags_section, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

pub async fn clusters(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_clusters()
        .max_results(100)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let names = output.clusters().to_vec();
    let clusters = each(names.clone(), |name| {
        let client = client.clone();
        async move {
            client
                .describe_cluster()
                .name(&name)
                .send()
                .await
                .ok()
                .and_then(|output| output.cluster().cloned())
        }
    })
    .await;
    let items = names
        .iter()
        .zip(clusters)
        .map(|(name, cluster)| {
            let vpc = cluster.as_ref().and_then(|c| c.resources_vpc_config());
            cluster_item(
                name,
                cluster
                    .as_ref()
                    .and_then(|c| c.version())
                    .unwrap_or_default(),
                cluster
                    .as_ref()
                    .and_then(|c| c.status())
                    .map(|s| s.as_str())
                    .unwrap_or_default(),
                endpoint(
                    vpc.is_some_and(|v| v.endpoint_public_access()),
                    vpc.is_some_and(|v| v.endpoint_private_access()),
                ),
                cluster.as_ref().and_then(|c| c.created_at()).map(timestamp),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

/// Who can reach the Kubernetes API.
pub fn endpoint(public: bool, private: bool) -> &'static str {
    match (public, private) {
        (true, true) => "public, private",
        (true, false) => "public",
        (false, true) => "private",
        (false, false) => "",
    }
}

fn status_tone(status: &str) -> Tone {
    match status {
        "ACTIVE" => Tone::Good,
        "CREATING" | "UPDATING" | "DELETING" => Tone::Accent,
        "" => Tone::Muted,
        _ => Tone::Bad,
    }
}

pub fn cluster_item(
    name: &str,
    version: &str,
    status: &str,
    endpoint: &str,
    created: Option<Timestamp>,
) -> Item {
    Item::new(
        name,
        name,
        vec![
            Cell::text(name),
            Cell::text(version),
            Cell::text(status).tone(status_tone(status)),
            Cell::muted(endpoint),
            Cell::time(created),
        ],
    )
    .opens(Kind::EksNodeGroups, Scope::EksCluster(name.to_owned()))
    .state(status)
}

pub async fn node_groups(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::EksCluster(cluster) = scope else {
        return Err(BackendError::Other(
            "node groups belong to a cluster".into(),
        ));
    };
    let output = client
        .list_nodegroups()
        .cluster_name(cluster)
        .max_results(100)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let names = output.nodegroups().to_vec();
    let groups = each(names.clone(), |name| {
        let client = client.clone();
        let cluster = cluster.clone();
        async move {
            client
                .describe_nodegroup()
                .cluster_name(&cluster)
                .nodegroup_name(&name)
                .send()
                .await
                .ok()
                .and_then(|output| output.nodegroup().cloned())
        }
    })
    .await;
    let items = names
        .iter()
        .zip(groups)
        .map(|(name, group)| {
            let scaling = group.as_ref().and_then(|g| g.scaling_config());
            let size = |value: Option<i32>| value.unwrap_or_default();
            node_group_item(
                name,
                group
                    .as_ref()
                    .and_then(|g| g.status())
                    .map(|s| s.as_str())
                    .unwrap_or_default(),
                &group
                    .as_ref()
                    .map(|g| g.instance_types().join(", "))
                    .unwrap_or_default(),
                [
                    size(scaling.and_then(|s| s.desired_size())),
                    size(scaling.and_then(|s| s.min_size())),
                    size(scaling.and_then(|s| s.max_size())),
                ],
                group
                    .as_ref()
                    .and_then(|g| g.capacity_type())
                    .map(|c| c.as_str())
                    .unwrap_or_default(),
                group.as_ref().and_then(|g| g.version()).unwrap_or_default(),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

/// A node group; `size` is the desired, minimum and maximum number of nodes.
pub fn node_group_item(
    name: &str,
    status: &str,
    instance_types: &str,
    size: [i32; 3],
    capacity: &str,
    version: &str,
) -> Item {
    let [desired, min, max] = size;
    Item::new(
        name,
        name,
        vec![
            Cell::text(name),
            Cell::text(status).tone(status_tone(status)),
            Cell::muted(instance_types),
            Cell::number(format!("{desired} ({min}–{max})"), i64::from(desired)),
            Cell::muted(capacity),
            Cell::text(version),
        ],
    )
    // what the scaling action starts from
    .state(desired.to_string())
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match (kind, scope) {
        (Kind::EksClusters, _) => {
            let output = client
                .describe_cluster()
                .name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let cluster = output
                .cluster()
                .ok_or_else(|| BackendError::Other(format!("cluster {} not found", item.id)))?;
            let vpc = cluster.resources_vpc_config();
            let logging: Vec<String> = cluster
                .logging()
                .map(|logging| {
                    logging
                        .cluster_logging()
                        .iter()
                        .filter(|setup| setup.enabled() == Some(true))
                        .flat_map(|setup| setup.types().iter().map(|t| t.as_str().to_owned()))
                        .collect()
                })
                .unwrap_or_default();
            Ok(Details {
                sections: vec![
                    Section::new("Cluster")
                        .field("Name", item.id.clone())
                        .field_opt("ARN", cluster.arn())
                        .field_opt("Version", cluster.version())
                        .field_opt("Platform version", cluster.platform_version())
                        .field_opt("Status", cluster.status().map(|s| s.as_str().to_owned()))
                        .field_opt("Role", cluster.role_arn())
                        .field("Created", when(cluster.created_at())),
                    Section::new("Network")
                        .field_opt("API endpoint", cluster.endpoint())
                        .field(
                            "Access",
                            endpoint(
                                vpc.is_some_and(|v| v.endpoint_public_access()),
                                vpc.is_some_and(|v| v.endpoint_private_access()),
                            ),
                        )
                        .field(
                            "Public from",
                            vpc.map(|v| v.public_access_cidrs().join(", "))
                                .unwrap_or_default(),
                        )
                        .field_opt("VPC", vpc.and_then(|v| v.vpc_id()))
                        .field(
                            "Subnets",
                            vpc.map(|v| v.subnet_ids().join(", ")).unwrap_or_default(),
                        )
                        .field(
                            "Security groups",
                            vpc.map(|v| v.security_group_ids().join(", "))
                                .unwrap_or_default(),
                        ),
                    Section::new("Logging").field(
                        "Control plane",
                        if logging.is_empty() {
                            "off".to_owned()
                        } else {
                            logging.join(", ")
                        },
                    ),
                    tags_section(
                        cluster
                            .tags()
                            .into_iter()
                            .flatten()
                            .map(|(key, value)| (Some(key.as_str()), Some(value.as_str()))),
                    ),
                ],
            })
        }
        (Kind::EksNodeGroups, Scope::EksCluster(cluster)) => {
            let group = node_group(client, cluster, &item.id, errors).await?;
            let scaling = group.scaling_config();
            let size = |value: Option<i32>| value.map(|v| v.to_string()).unwrap_or_default();
            let issues: Vec<String> = group
                .health()
                .map(|health| {
                    health
                        .issues()
                        .iter()
                        .map(|issue| {
                            format!(
                                "{}: {}",
                                issue.code().map(|c| c.as_str()).unwrap_or_default(),
                                issue.message().unwrap_or_default()
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(Details {
                sections: vec![
                    Section::new("Node group")
                        .field("Name", item.id.clone())
                        .field_opt("ARN", group.nodegroup_arn())
                        .field_opt("Status", group.status().map(|s| s.as_str().to_owned()))
                        .field_opt("Version", group.version())
                        .field_opt("Release", group.release_version())
                        .field_opt("AMI type", group.ami_type().map(|t| t.as_str().to_owned()))
                        .field("Instance types", group.instance_types().join(", "))
                        .field_opt(
                            "Capacity",
                            group.capacity_type().map(|c| c.as_str().to_owned()),
                        )
                        .field_opt("Disk", group.disk_size().map(|size| format!("{size} GiB")))
                        .field_opt("Node role", group.node_role())
                        .field("Subnets", group.subnets().join(", "))
                        .field("Created", when(group.created_at()))
                        .field("Modified", when(group.modified_at())),
                    Section::new("Size")
                        .field("Desired", size(scaling.and_then(|s| s.desired_size())))
                        .field("Minimum", size(scaling.and_then(|s| s.min_size())))
                        .field("Maximum", size(scaling.and_then(|s| s.max_size()))),
                    Section::new("Health").field(
                        "Issues",
                        if issues.is_empty() {
                            "none".to_owned()
                        } else {
                            issues.join("\n")
                        },
                    ),
                    tags_section(
                        group
                            .tags()
                            .into_iter()
                            .flatten()
                            .map(|(key, value)| (Some(key.as_str()), Some(value.as_str()))),
                    ),
                ],
            })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no EKS kind"))),
    }
}

async fn node_group(
    client: &Client,
    cluster: &str,
    name: &str,
    errors: &Errors,
) -> Result<aws_sdk_eks::types::Nodegroup> {
    client
        .describe_nodegroup()
        .cluster_name(cluster)
        .nodegroup_name(name)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?
        .nodegroup()
        .cloned()
        .ok_or_else(|| BackendError::Other(format!("node group {name} not found")))
}

pub async fn act(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    action: Action,
    inputs: &[String],
    errors: &Errors,
) -> Result<Outcome> {
    match (kind, scope, action) {
        (Kind::EksNodeGroups, Scope::EksCluster(cluster), Action::SetDesiredCount) => {
            let desired: i32 = input(inputs, 0, "Desired size")?
                .parse()
                .map_err(|_| BackendError::Other("the desired size is a number".into()))?;
            // AWS wants the whole scaling config: the minimum and maximum stay
            let current = node_group(client, cluster, &item.id, errors).await?;
            let scaling = current.scaling_config();
            let (min, max) = (
                scaling.and_then(|s| s.min_size()).unwrap_or_default(),
                scaling.and_then(|s| s.max_size()).unwrap_or_default(),
            );
            if desired < min || desired > max {
                return Err(BackendError::Other(format!(
                    "{} takes between {min} and {max} nodes",
                    item.name
                )));
            }
            client
                .update_nodegroup_config()
                .cluster_name(cluster)
                .nodegroup_name(&item.id)
                .scaling_config(
                    NodegroupScalingConfig::builder()
                        .desired_size(desired)
                        .min_size(min)
                        .max_size(max)
                        .build(),
                )
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "{} scales to {desired} nodes",
                item.name
            )))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for {kind:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_groups_show_their_size() {
        let item = node_group_item(
            "workers",
            "ACTIVE",
            "t4g.large",
            [3, 2, 6],
            "ON_DEMAND",
            "1.31",
        );
        assert_eq!(item.cells[3].text, "3 (2–6)");
        assert_eq!(item.state.as_deref(), Some("3"));
        assert_eq!(endpoint(true, true), "public, private");
    }
}
