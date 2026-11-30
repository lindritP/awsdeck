//! Route 53: hosted zones and their records; creating, changing and deleting records.

use aws_sdk_route53::{
    Client,
    types::{Change, ChangeAction, ChangeBatch, ResourceRecord, ResourceRecordSet, RrType},
};

use super::input;
use crate::{
    backend::BackendError,
    catalog::RecordId,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// `www.example.com.` → `www.example.com`; Route 53 writes `*` as `\052`.
fn display_name(name: &str) -> String {
    name.trim_end_matches('.').replace("\\052", "*")
}

/// `/hostedzone/Z0123` → `Z0123`
fn zone_id(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

pub async fn zones(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_hosted_zones()
        .max_items(100)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .hosted_zones()
        .iter()
        .map(|zone| {
            let id = zone_id(zone.id());
            let name = display_name(zone.name());
            let private = zone.config().is_some_and(|config| config.private_zone());
            let records = zone.resource_record_set_count().unwrap_or_default();
            Item::new(
                id,
                &name,
                vec![
                    Cell::text(&name),
                    if private {
                        Cell::text("private").tone(Tone::Accent)
                    } else {
                        Cell::muted("public")
                    },
                    Cell::number(records.to_string(), records),
                    Cell::muted(id),
                    Cell::muted(
                        zone.config()
                            .and_then(|config| config.comment())
                            .unwrap_or_default(),
                    ),
                ],
            )
            .state(if private { "private" } else { "public" })
            .opens(Kind::Route53Records, Scope::Zone(id.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output
            .is_truncated()
            .then(|| output.next_marker().map(ToOwned::to_owned))
            .flatten(),
    })
}

/// Pages of records continue at a name, type and set identifier; the token carries them separated by tabs.
pub async fn records(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Zone(zone) = scope else {
        return Err(BackendError::Other(
            "records belong to a hosted zone".into(),
        ));
    };
    let mut request = client
        .list_resource_record_sets()
        .hosted_zone_id(zone)
        .max_items(300);
    if let Some(token) = &token {
        let mut parts = token.split('\t');
        request = request
            .set_start_record_name(parts.next().map(ToOwned::to_owned))
            .set_start_record_type(parts.next().map(RrType::from))
            .set_start_record_identifier(
                parts
                    .next()
                    .filter(|set| !set.is_empty())
                    .map(ToOwned::to_owned),
            );
    }
    let output = request.send().await.map_err(|error| errors.sdk(error))?;
    let apex = output
        .resource_record_sets()
        .iter()
        .find(|record| *record.r#type() == RrType::Soa)
        .map(|record| record.name().to_owned());
    let items = output
        .resource_record_sets()
        .iter()
        .map(|record| record_item(record, apex.as_deref()))
        .collect();
    let next = output.is_truncated().then(|| {
        [
            output.next_record_name().unwrap_or_default(),
            output
                .next_record_type()
                .map(|t| t.as_str())
                .unwrap_or_default(),
            output.next_record_identifier().unwrap_or_default(),
        ]
        .join("\t")
    });
    Ok(Page { items, next })
}

fn routing(record: &ResourceRecordSet) -> String {
    if let Some(weight) = record.weight() {
        format!("weighted {weight}")
    } else if let Some(region) = record.region() {
        format!("latency {}", region.as_str())
    } else if let Some(failover) = record.failover() {
        format!("failover {}", failover.as_str().to_lowercase())
    } else if record.geo_location().is_some() {
        "geolocation".into()
    } else if record.multi_value_answer() == Some(true) {
        "multivalue".into()
    } else if record.set_identifier().is_some() {
        "routed".into()
    } else {
        String::new()
    }
}

fn record_item(record: &ResourceRecordSet, apex: Option<&str>) -> Item {
    let kind = record.r#type().as_str();
    let name = display_name(record.name());
    let (value, alias) = match record.alias_target() {
        Some(alias) => (format!("alias → {}", display_name(alias.dns_name())), true),
        None => (
            record
                .resource_records()
                .iter()
                .map(|r| r.value())
                .collect::<Vec<_>>()
                .join(", "),
            false,
        ),
    };
    let state = if (kind == "SOA" || kind == "NS") && Some(record.name()) == apex {
        "apex"
    } else if alias {
        "alias"
    } else if record.set_identifier().is_some() {
        "routed"
    } else {
        "simple"
    };
    let ttl = record.ttl();
    Item::new(
        RecordId::format(record.name(), kind, record.set_identifier()),
        &name,
        vec![
            Cell::text(&name),
            Cell::text(kind).tone(Tone::Accent),
            match ttl {
                Some(ttl) => Cell::number(ttl.to_string(), ttl),
                None => Cell::empty(),
            },
            if alias {
                Cell::muted(value)
            } else {
                Cell::text(value)
            },
            Cell::muted(routing(record)),
        ],
    )
    .state(state)
}

/// The record with this ID, as Route 53 has it now.
async fn find(client: &Client, zone: &str, id: &str, errors: &Errors) -> Result<ResourceRecordSet> {
    let wanted = RecordId::parse(id);
    let output = client
        .list_resource_record_sets()
        .hosted_zone_id(zone)
        .start_record_name(wanted.name)
        .start_record_type(RrType::from(wanted.kind))
        .set_start_record_identifier(wanted.set.map(ToOwned::to_owned))
        .max_items(1)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    output
        .resource_record_sets()
        .iter()
        .find(|record| {
            record.name() == wanted.name
                && record.r#type().as_str() == wanted.kind
                && record.set_identifier() == wanted.set
        })
        .cloned()
        .ok_or_else(|| BackendError::Other(format!("record {id} not found")))
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match (kind, scope) {
        (Kind::Route53Zones, _) => {
            let output = client
                .get_hosted_zone()
                .id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let zone = output
                .hosted_zone()
                .ok_or_else(|| BackendError::Other(format!("zone {} not found", item.name)))?;
            let servers = output
                .delegation_set()
                .map(|set| set.name_servers().join("\n"))
                .unwrap_or_default();
            let vpcs: Vec<String> = output
                .vpcs()
                .iter()
                .map(|vpc| {
                    format!(
                        "{} ({})",
                        vpc.vpc_id().unwrap_or_default(),
                        vpc.vpc_region().map(|r| r.as_str()).unwrap_or_default()
                    )
                })
                .collect();
            Ok(Details {
                sections: vec![
                    Section::new("Hosted zone")
                        .field("Name", display_name(zone.name()))
                        .field("ID", zone_id(zone.id()))
                        .field(
                            "Type",
                            if zone.config().is_some_and(|c| c.private_zone()) {
                                "private"
                            } else {
                                "public"
                            },
                        )
                        .field(
                            "Records",
                            zone.resource_record_set_count()
                                .unwrap_or_default()
                                .to_string(),
                        )
                        .field_opt("Comment", zone.config().and_then(|c| c.comment()))
                        .field("Name servers", servers)
                        .field("VPCs", vpcs.join(", ")),
                ],
            })
        }
        (Kind::Route53Records, Scope::Zone(zone)) => {
            let record = find(client, zone, &item.id, errors).await?;
            let values = match record.alias_target() {
                Some(alias) => format!(
                    "alias → {} (zone {}, health {})",
                    display_name(alias.dns_name()),
                    alias.hosted_zone_id(),
                    if alias.evaluate_target_health() {
                        "evaluated"
                    } else {
                        "not evaluated"
                    }
                ),
                None => record
                    .resource_records()
                    .iter()
                    .map(|r| r.value())
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            Ok(Details {
                sections: vec![
                    Section::new("Record")
                        .field("Name", display_name(record.name()))
                        .field("Type", record.r#type().as_str())
                        .field_opt("TTL", record.ttl().map(|ttl| format!("{ttl} s")))
                        .field("Values", values)
                        .field_opt("Set identifier", record.set_identifier())
                        .field("Routing", routing(&record))
                        .field_opt("Health check", record.health_check_id()),
                ],
            })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no Route 53 kind"))),
    }
}

/// `1.2.3.4, 5.6.7.8` or `"v=spf1 -all", "a, b"`: commas inside quotes belong to the value.
pub fn parse_values(text: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for c in text.chars() {
        match c {
            _ if escaped => {
                current.push(c);
                escaped = false;
            }
            '\\' => {
                current.push(c);
                escaped = true;
            }
            '"' => {
                current.push(c);
                quoted = !quoted;
            }
            ',' if !quoted => values.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    values.push(current);
    values
        .into_iter()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect()
}

fn build_error(error: impl std::fmt::Display) -> BackendError {
    BackendError::Other(error.to_string())
}

fn simple_record(name: &str, kind: &str, ttl: &str, values: &str) -> Result<ResourceRecordSet> {
    let ttl: i64 = ttl
        .trim()
        .parse()
        .map_err(|_| BackendError::Other(format!("TTL {ttl:?} is no number of seconds")))?;
    let values = parse_values(values);
    if values.is_empty() {
        return Err(BackendError::Other("Values are missing".into()));
    }
    let records = values
        .into_iter()
        .map(|value| {
            ResourceRecord::builder()
                .value(value)
                .build()
                .map_err(build_error)
        })
        .collect::<Result<Vec<_>>>()?;
    ResourceRecordSet::builder()
        .name(name)
        .r#type(RrType::from(kind.trim().to_uppercase().as_str()))
        .ttl(ttl)
        .set_resource_records(Some(records))
        .build()
        .map_err(build_error)
}

async fn change(
    client: &Client,
    zone: &str,
    action: ChangeAction,
    record: ResourceRecordSet,
    errors: &Errors,
) -> Result<String> {
    let change = Change::builder()
        .action(action)
        .resource_record_set(record)
        .build()
        .map_err(build_error)?;
    let output = client
        .change_resource_record_sets()
        .hosted_zone_id(zone)
        .change_batch(
            ChangeBatch::builder()
                .changes(change)
                .comment("cloudeck")
                .build()
                .map_err(build_error)?,
        )
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    Ok(output
        .change_info()
        .map(|info| info.status().as_str().to_lowercase())
        .unwrap_or_default())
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
    let zone = match (kind, scope) {
        (Kind::Route53Zones, _) => item.id.as_str(),
        (_, Scope::Zone(zone)) => zone.as_str(),
        _ => {
            return Err(BackendError::Other(
                "records belong to a hosted zone".into(),
            ));
        }
    };
    let field = |index: usize| inputs.get(index).map(String::as_str).unwrap_or_default();
    match action {
        Action::CreateRecord => {
            let name = input(inputs, 0, "Name")?;
            let kind = input(inputs, 1, "Type")?;
            let record = simple_record(name, kind, field(2), field(3))?;
            let status = change(client, zone, ChangeAction::Create, record, errors).await?;
            Ok(Outcome::message(format!(
                "{kind} record {name} created ({status}); live within a minute"
            )))
        }
        Action::ChangeRecord => {
            let current = find(client, zone, &item.id, errors).await?;
            let record = simple_record(
                current.name(),
                current.r#type().as_str(),
                field(0),
                field(1),
            )?;
            let status = change(client, zone, ChangeAction::Upsert, record, errors).await?;
            Ok(Outcome::message(format!(
                "{} changed ({status}); live within a minute",
                item.name
            )))
        }
        Action::DeleteRecord => {
            // a deletion has to name the record exactly as it is
            let current = find(client, zone, &item.id, errors).await?;
            let status = change(client, zone, ChangeAction::Delete, current, errors).await?;
            Ok(Outcome::message(format!(
                "{} {} deleted ({status})",
                RecordId::parse(&item.id).kind,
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
    fn values_split_at_commas_outside_quotes() {
        assert_eq!(parse_values("1.2.3.4, 5.6.7.8"), ["1.2.3.4", "5.6.7.8"]);
        assert_eq!(
            parse_values(r#""v=DKIM1; k=rsa", "a, b", "say \"hi\", ok""#),
            [r#""v=DKIM1; k=rsa""#, r#""a, b""#, r#""say \"hi\", ok""#]
        );
        assert_eq!(
            parse_values("10 mail.example.com."),
            ["10 mail.example.com."]
        );
        assert!(parse_values(" , ").is_empty());
    }

    #[test]
    fn names_as_people_write_them() {
        assert_eq!(display_name("\\052.example.com."), "*.example.com");
        assert_eq!(zone_id("/hostedzone/Z0123456789ABC"), "Z0123456789ABC");
    }

    #[test]
    fn record_ids_round_trip() {
        let id = RecordId::format("www.example.com.", "A", Some("eu blue"));
        assert_eq!(
            RecordId::parse(&id),
            RecordId {
                name: "www.example.com.",
                kind: "A",
                set: Some("eu blue")
            }
        );
        assert_eq!(RecordId::parse("example.com. MX").set, None);
    }
}
