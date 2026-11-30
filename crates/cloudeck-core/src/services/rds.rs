//! RDS: database instances and their snapshots.

use aws_sdk_rds::Client;
use jiff::Timestamp;

use super::{tags_section, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

fn status_tone(status: &str) -> Tone {
    match status {
        "available" => Tone::Good,
        "stopped" => Tone::Muted,
        "failed"
        | "incompatible-parameters"
        | "incompatible-restore"
        | "storage-full"
        | "inaccessible-encryption-credentials" => Tone::Bad,
        _ => Tone::Warn,
    }
}

pub async fn instances(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .describe_db_instances()
        .max_records(100)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .db_instances()
        .iter()
        .map(|db| {
            let id = db.db_instance_identifier().unwrap_or_default();
            let status = db.db_instance_status().unwrap_or_default();
            let storage = db.allocated_storage().unwrap_or_default();
            Item::new(
                id,
                id,
                vec![
                    Cell::text(id),
                    Cell::text(format!(
                        "{} {}",
                        db.engine().unwrap_or_default(),
                        db.engine_version().unwrap_or_default()
                    )),
                    Cell::muted(db.db_instance_class().unwrap_or_default()),
                    Cell::text(status).tone(status_tone(status)),
                    Cell::number(format!("{storage} GiB"), storage.into()),
                    Cell::muted(db.availability_zone().unwrap_or_default()),
                    Cell::time(db.instance_create_time().map(timestamp)),
                ],
            )
            .state(status)
            .opens(Kind::RdsSnapshots, Scope::Database(id.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output.marker().map(ToOwned::to_owned),
    })
}

pub async fn snapshots(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Database(database) = scope else {
        return Err(BackendError::Other("snapshots belong to a database".into()));
    };
    let output = client
        .describe_db_snapshots()
        .db_instance_identifier(database)
        .max_records(100)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut snapshots: Vec<_> = output.db_snapshots().iter().collect();
    snapshots
        .sort_by_key(|snapshot| std::cmp::Reverse(snapshot.snapshot_create_time().map(timestamp)));
    let items = snapshots
        .into_iter()
        .map(|snapshot| {
            let id = snapshot.db_snapshot_identifier().unwrap_or_default();
            let status = snapshot.status().unwrap_or_default();
            let size = snapshot.allocated_storage().unwrap_or_default();
            let kind = snapshot.snapshot_type().unwrap_or_default();
            Item::new(
                id,
                id,
                vec![
                    Cell::text(id),
                    Cell::muted(kind),
                    Cell::text(status).tone(if status == "available" {
                        Tone::Good
                    } else {
                        Tone::Warn
                    }),
                    Cell::number(format!("{size} GiB"), size.into()),
                    Cell::time(snapshot.snapshot_create_time().map(timestamp)),
                ],
            )
            .state(kind)
        })
        .collect();
    Ok(Page {
        items,
        next: output.marker().map(ToOwned::to_owned),
    })
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match kind {
        Kind::RdsInstances => {
            let output = client
                .describe_db_instances()
                .db_instance_identifier(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let db = output
                .db_instances()
                .first()
                .ok_or_else(|| BackendError::Other(format!("database {} not found", item.id)))?;
            let yes_no = |value: Option<bool>| if value == Some(true) { "yes" } else { "no" };
            let endpoint = db
                .endpoint()
                .map(|endpoint| {
                    format!(
                        "{}:{}",
                        endpoint.address().unwrap_or_default(),
                        endpoint.port().unwrap_or_default()
                    )
                })
                .unwrap_or_default();
            let groups: Vec<&str> = db
                .vpc_security_groups()
                .iter()
                .filter_map(|group| group.vpc_security_group_id())
                .collect();
            let storage = format!(
                "{} GiB {}{}",
                db.allocated_storage().unwrap_or_default(),
                db.storage_type().unwrap_or_default(),
                db.iops()
                    .map(|iops| format!(", {iops} IOPS"))
                    .unwrap_or_default()
            );
            Ok(Details {
                sections: vec![
                    Section::new("Database")
                        .field_opt("Identifier", db.db_instance_identifier())
                        .field(
                            "Engine",
                            format!(
                                "{} {}",
                                db.engine().unwrap_or_default(),
                                db.engine_version().unwrap_or_default()
                            ),
                        )
                        .field_opt("Class", db.db_instance_class())
                        .field_opt("Status", db.db_instance_status())
                        .field("Endpoint", endpoint)
                        .field_opt("Database name", db.db_name())
                        .field_opt("Master user", db.master_username())
                        .field_opt("Zone", db.availability_zone())
                        .field("Multi-AZ", yes_no(db.multi_az()))
                        .field("Storage", storage)
                        .field("Encrypted", yes_no(db.storage_encrypted()))
                        .field("Public", yes_no(db.publicly_accessible()))
                        .field("Deletion protection", yes_no(db.deletion_protection()))
                        .field(
                            "Backups kept",
                            format!("{} days", db.backup_retention_period().unwrap_or_default()),
                        )
                        .field_opt("Backup window", db.preferred_backup_window())
                        .field_opt("Maintenance", db.preferred_maintenance_window())
                        .field("Latest restorable", when(db.latest_restorable_time()))
                        .field("Created", when(db.instance_create_time()))
                        .field_opt("ARN", db.db_instance_arn()),
                    Section::new("Network")
                        .field_opt("VPC", db.db_subnet_group().and_then(|group| group.vpc_id()))
                        .field_opt(
                            "Subnet group",
                            db.db_subnet_group()
                                .and_then(|group| group.db_subnet_group_name()),
                        )
                        .field("Security groups", groups.join(", ")),
                    tags_section(db.tag_list().iter().map(|t| (t.key(), t.value()))),
                ],
            })
        }
        Kind::RdsSnapshots => {
            let output = client
                .describe_db_snapshots()
                .db_snapshot_identifier(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let snapshot = output
                .db_snapshots()
                .first()
                .ok_or_else(|| BackendError::Other(format!("snapshot {} not found", item.id)))?;
            Ok(Details {
                sections: vec![
                    Section::new("Snapshot")
                        .field_opt("Identifier", snapshot.db_snapshot_identifier())
                        .field_opt("Database", snapshot.db_instance_identifier())
                        .field_opt("Type", snapshot.snapshot_type())
                        .field_opt("Status", snapshot.status())
                        .field(
                            "Engine",
                            format!(
                                "{} {}",
                                snapshot.engine().unwrap_or_default(),
                                snapshot.engine_version().unwrap_or_default()
                            ),
                        )
                        .field(
                            "Size",
                            format!("{} GiB", snapshot.allocated_storage().unwrap_or_default()),
                        )
                        .field(
                            "Encrypted",
                            if snapshot.encrypted() == Some(true) {
                                "yes"
                            } else {
                                "no"
                            },
                        )
                        .field("Created", when(snapshot.snapshot_create_time()))
                        .field_opt("ARN", snapshot.db_snapshot_arn()),
                    tags_section(snapshot.tag_list().iter().map(|t| (t.key(), t.value()))),
                ],
            })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no RDS kind"))),
    }
}

/// `shop-db-cloudeck-20261130-1405`: snapshot names allow letters, digits and hyphens.
pub fn snapshot_name(database: &str, now: Timestamp) -> String {
    format!("{database}-cloudeck-{}", now.strftime("%Y%m%d-%H%M"))
}

pub async fn act(
    client: &Client,
    kind: Kind,
    item: &Item,
    action: Action,
    inputs: &[String],
    errors: &Errors,
) -> Result<Outcome> {
    let id = &item.id;
    match (kind, action) {
        (Kind::RdsInstances, Action::Start) => {
            client
                .start_db_instance()
                .db_instance_identifier(id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Starting {id}")))
        }
        (Kind::RdsInstances, Action::Stop) => {
            client
                .stop_db_instance()
                .db_instance_identifier(id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Stopping {id}; AWS starts it again after 7 days"
            )))
        }
        (Kind::RdsInstances, Action::Reboot) => {
            client
                .reboot_db_instance()
                .db_instance_identifier(id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Rebooting {id}")))
        }
        (Kind::RdsInstances, Action::Snapshot) => {
            let name = inputs
                .first()
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map_or_else(|| snapshot_name(id, Timestamp::now()), ToOwned::to_owned);
            client
                .create_db_snapshot()
                .db_instance_identifier(id)
                .db_snapshot_identifier(&name)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Creating snapshot {name} of {id}"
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
    fn snapshot_names_have_date_and_time() {
        let now: Timestamp = "2026-11-30T14:05:00Z".parse().unwrap();
        assert_eq!(
            snapshot_name("shop-db", now),
            "shop-db-cloudeck-20261130-1405"
        );
    }
}
