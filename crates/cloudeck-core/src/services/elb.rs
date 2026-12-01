//! Elastic Load Balancing (v2): application, network and gateway load balancers, their target groups and the health
//! of each target.

use aws_sdk_elasticloadbalancingv2::{Client, types::Action as ListenerAction};
use jiff::Timestamp;

use super::{each, tags_section, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    resource::{Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

pub async fn load_balancers(
    client: &Client,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let output = client
        .describe_load_balancers()
        .page_size(100)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .load_balancers()
        .iter()
        .map(|lb| {
            load_balancer_item(
                lb.load_balancer_arn().unwrap_or_default(),
                lb.load_balancer_name().unwrap_or_default(),
                lb.r#type().map(|t| t.as_str()).unwrap_or_default(),
                lb.scheme().map(|s| s.as_str()).unwrap_or_default(),
                lb.state()
                    .and_then(|state| state.code())
                    .map(|code| code.as_str())
                    .unwrap_or_default(),
                lb.dns_name().unwrap_or_default(),
                lb.created_time().map(timestamp),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_marker().map(ToOwned::to_owned),
    })
}

pub fn load_balancer_item(
    arn: &str,
    name: &str,
    kind: &str,
    scheme: &str,
    state: &str,
    dns: &str,
    created: Option<Timestamp>,
) -> Item {
    Item::new(
        arn,
        name,
        vec![
            Cell::text(name),
            Cell::text(kind),
            Cell::muted(scheme),
            Cell::text(state).tone(match state {
                "active" => Tone::Good,
                "provisioning" => Tone::Accent,
                _ => Tone::Bad,
            }),
            Cell::muted(dns),
            Cell::time(created),
        ],
    )
    .opens(Kind::TargetGroups, Scope::LoadBalancer(arn.to_owned()))
    .state(state)
}

pub async fn target_groups(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::LoadBalancer(arn) = scope else {
        return Err(BackendError::Other(
            "target groups belong to a load balancer".into(),
        ));
    };
    let output = client
        .describe_target_groups()
        .load_balancer_arn(arn)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let groups = output.target_groups().to_vec();
    // the health of every target, to count the healthy ones
    let health = each(
        groups
            .iter()
            .map(|group| group.target_group_arn().unwrap_or_default().to_owned())
            .collect(),
        |arn: String| {
            let client = client.clone();
            async move {
                client
                    .describe_target_health()
                    .target_group_arn(&arn)
                    .send()
                    .await
                    .map(|output| {
                        let states: Vec<String> = output
                            .target_health_descriptions()
                            .iter()
                            .map(|target| {
                                target
                                    .target_health()
                                    .and_then(|health| health.state())
                                    .map(|state| state.as_str().to_owned())
                                    .unwrap_or_default()
                            })
                            .collect();
                        (
                            states.iter().filter(|state| *state == "healthy").count(),
                            states.len(),
                        )
                    })
                    .ok()
            }
        },
    )
    .await;
    let items = groups
        .iter()
        .zip(health)
        .map(|(group, health)| {
            let protocol = group.protocol().map(|p| p.as_str()).unwrap_or_default();
            let port = group.port().map(|p| p.to_string()).unwrap_or_default();
            let check = format!(
                "{} {}",
                group
                    .health_check_protocol()
                    .map(|p| p.as_str())
                    .unwrap_or_default(),
                group.health_check_path().unwrap_or_default()
            );
            target_group_item(
                group.target_group_arn().unwrap_or_default(),
                group.target_group_name().unwrap_or_default(),
                &if port.is_empty() {
                    protocol.to_owned()
                } else {
                    format!("{protocol}:{port}")
                },
                group.target_type().map(|t| t.as_str()).unwrap_or_default(),
                health,
                check.trim(),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_marker().map(ToOwned::to_owned),
    })
}

/// A target group; `health` is how many targets are healthy of how many, if it could be read.
pub fn target_group_item(
    arn: &str,
    name: &str,
    protocol: &str,
    target_type: &str,
    health: Option<(usize, usize)>,
    check: &str,
) -> Item {
    let healthy = match health {
        Some((healthy, total)) => {
            let tone = if total == 0 {
                Tone::Muted
            } else if healthy == total {
                Tone::Good
            } else if healthy == 0 {
                Tone::Bad
            } else {
                Tone::Warn
            };
            Cell::number(format!("{healthy}/{total}"), healthy as i64).tone(tone)
        }
        None => Cell::empty(),
    };
    Item::new(
        arn,
        name,
        vec![
            Cell::text(name),
            Cell::text(protocol),
            Cell::muted(target_type),
            healthy,
            Cell::muted(check),
        ],
    )
    .opens(Kind::Targets, Scope::TargetGroup(arn.to_owned()))
}

pub async fn targets(client: &Client, scope: &Scope, errors: &Errors) -> Result<Page> {
    let Scope::TargetGroup(arn) = scope else {
        return Err(BackendError::Other(
            "targets belong to a target group".into(),
        ));
    };
    let output = client
        .describe_target_health()
        .target_group_arn(arn)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .target_health_descriptions()
        .iter()
        .map(|description| {
            let target = description.target();
            let health = description.target_health();
            target_item(
                target.and_then(|t| t.id()).unwrap_or_default(),
                target.and_then(|t| t.port()),
                target
                    .and_then(|t| t.availability_zone())
                    .unwrap_or_default(),
                health
                    .and_then(|h| h.state())
                    .map(|s| s.as_str())
                    .unwrap_or_default(),
                health
                    .and_then(|h| h.description().or(h.reason().map(|r| r.as_str())))
                    .unwrap_or_default(),
            )
        })
        .collect();
    Ok(Page { items, next: None })
}

/// A target: an instance, an IP address or a Lambda function; its ID is `id:port`.
pub fn target_item(id: &str, port: Option<i32>, zone: &str, health: &str, reason: &str) -> Item {
    let key = match port {
        Some(port) => format!("{id}:{port}"),
        None => id.to_owned(),
    };
    Item::new(
        key,
        id,
        vec![
            Cell::text(id),
            match port {
                Some(port) => Cell::number(port.to_string(), i64::from(port)),
                None => Cell::empty(),
            },
            Cell::muted(zone),
            Cell::text(health).tone(match health {
                "healthy" => Tone::Good,
                "unhealthy" => Tone::Bad,
                "initial" | "draining" => Tone::Accent,
                _ => Tone::Muted,
            }),
            Cell::muted(reason),
        ],
    )
    .state(health)
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match kind {
        Kind::LoadBalancers => {
            let output = client
                .describe_load_balancers()
                .load_balancer_arns(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let lb = output.load_balancers().first().ok_or_else(|| {
                BackendError::Other(format!("load balancer {} not found", item.name))
            })?;
            let listeners = client
                .describe_listeners()
                .load_balancer_arn(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let mut listener_section = Section::new("Listeners");
            for listener in listeners.listeners() {
                let port = format!(
                    "{}:{}",
                    listener.protocol().map(|p| p.as_str()).unwrap_or_default(),
                    listener.port().unwrap_or_default()
                );
                let actions: Vec<String> = listener.default_actions().iter().map(action).collect();
                listener_section = listener_section.field(&port, actions.join("; "));
            }
            let tags = client
                .describe_tags()
                .resource_arns(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Details {
                sections: vec![
                    Section::new("Load balancer")
                        .field("Name", item.name.clone())
                        .field("ARN", item.id.clone())
                        .field_opt("Type", lb.r#type().map(|t| t.as_str().to_owned()))
                        .field_opt("Scheme", lb.scheme().map(|s| s.as_str().to_owned()))
                        .field_opt(
                            "State",
                            lb.state()
                                .and_then(|s| s.code())
                                .map(|c| c.as_str().to_owned()),
                        )
                        .field_opt("DNS name", lb.dns_name())
                        .field_opt("VPC", lb.vpc_id())
                        .field(
                            "Zones",
                            lb.availability_zones()
                                .iter()
                                .filter_map(|zone| zone.zone_name())
                                .collect::<Vec<_>>()
                                .join(", "),
                        )
                        .field("Security groups", lb.security_groups().join(", "))
                        .field_opt(
                            "IP addresses",
                            lb.ip_address_type().map(|t| t.as_str().to_owned()),
                        )
                        .field("Created", when(lb.created_time())),
                    listener_section,
                    tags_section(
                        tags.tag_descriptions()
                            .iter()
                            .flat_map(|description| description.tags())
                            .map(|tag| (tag.key(), tag.value())),
                    ),
                ],
            })
        }
        Kind::TargetGroups => {
            let output = client
                .describe_target_groups()
                .target_group_arns(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let group = output.target_groups().first().ok_or_else(|| {
                BackendError::Other(format!("target group {} not found", item.name))
            })?;
            let number = |value: Option<i32>| value.map(|v| v.to_string()).unwrap_or_default();
            Ok(Details {
                sections: vec![
                    Section::new("Target group")
                        .field("Name", item.name.clone())
                        .field("ARN", item.id.clone())
                        .field_opt("Protocol", group.protocol().map(|p| p.as_str().to_owned()))
                        .field("Port", number(group.port()))
                        .field_opt(
                            "Target type",
                            group.target_type().map(|t| t.as_str().to_owned()),
                        )
                        .field_opt("VPC", group.vpc_id())
                        .field("Load balancers", group.load_balancer_arns().join("\n")),
                    Section::new("Health check")
                        .field_opt(
                            "Protocol",
                            group.health_check_protocol().map(|p| p.as_str().to_owned()),
                        )
                        .field_opt("Path", group.health_check_path())
                        .field_opt("Port", group.health_check_port())
                        .field_opt(
                            "Every",
                            group
                                .health_check_interval_seconds()
                                .map(|s| super::duration(i64::from(s))),
                        )
                        .field_opt(
                            "Timeout",
                            group
                                .health_check_timeout_seconds()
                                .map(|s| super::duration(i64::from(s))),
                        )
                        .field("Healthy after", number(group.healthy_threshold_count()))
                        .field("Unhealthy after", number(group.unhealthy_threshold_count()))
                        .field_opt(
                            "Success codes",
                            group
                                .matcher()
                                .and_then(|m| m.http_code().or(m.grpc_code())),
                        ),
                ],
            })
        }
        // what the list shows is all AWS says about a target
        _ => Ok(super::cell_details(kind, item)),
    }
}

/// What a listener does: `forward to shop-api`, `redirect to HTTPS:443`, `fixed 404`.
fn action(action: &ListenerAction) -> String {
    let kind = action.r#type().map(|t| t.as_str()).unwrap_or_default();
    match kind {
        "forward" => {
            let name = |arn: &str| arn.split('/').nth(1).unwrap_or(arn).to_owned();
            let groups: Vec<String> = match action.forward_config() {
                Some(config) => config
                    .target_groups()
                    .iter()
                    .filter_map(|group| group.target_group_arn())
                    .map(name)
                    .collect(),
                None => action.target_group_arn().map(name).into_iter().collect(),
            };
            format!("forward to {}", groups.join(", "))
        }
        "redirect" => match action.redirect_config() {
            Some(redirect) => format!(
                "redirect to {}:{}",
                redirect.protocol().unwrap_or("#{protocol}"),
                redirect.port().unwrap_or("#{port}")
            ),
            None => "redirect".into(),
        },
        "fixed-response" => format!(
            "fixed {}",
            action
                .fixed_response_config()
                .and_then(|config| config.status_code())
                .unwrap_or_default()
        ),
        other => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healthy_targets_are_counted() {
        let item = target_group_item(
            "arn",
            "shop-api",
            "HTTP:8080",
            "ip",
            Some((1, 2)),
            "HTTP /health",
        );
        assert_eq!(item.cells[3].text, "1/2");
        assert_eq!(item.cells[3].tone, Tone::Warn);
        let target = target_item("10.0.1.17", Some(8080), "eu-central-1a", "healthy", "");
        assert_eq!(target.id, "10.0.1.17:8080");
    }
}
