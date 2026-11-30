//! AWS Backup: vaults, their recovery points, backup jobs; starting a backup now.

use aws_sdk_backup::Client;

use super::{bytes, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// The name of a resource, else the end of its ARN: `…:instance/i-0abc` → `i-0abc`.
fn resource(name: Option<&str>, arn: Option<&str>) -> String {
    name.filter(|name| !name.is_empty())
        .or_else(|| arn.and_then(|arn| arn.rsplit([':', '/']).next()))
        .unwrap_or_default()
        .to_owned()
}

fn size(value: Option<i64>) -> Cell {
    match value {
        Some(size) if size > 0 => Cell::number(bytes(size as u64), size),
        _ => Cell::empty(),
    }
}

fn state_tone(state: &str) -> Tone {
    match state {
        "COMPLETED" => Tone::Good,
        "FAILED" | "ABORTED" | "EXPIRED" | "PARTIAL" => Tone::Bad,
        "DELETING" | "STOPPED" => Tone::Muted,
        _ => Tone::Accent,
    }
}

pub async fn vaults(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_backup_vaults()
        .max_results(1000)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .backup_vault_list()
        .iter()
        .map(|vault| {
            let name = vault.backup_vault_name().unwrap_or_default();
            let points = vault.number_of_recovery_points();
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::number(points.to_string(), points),
                    if vault.locked() == Some(true) {
                        Cell::text("yes").tone(Tone::Good)
                    } else {
                        Cell::muted("no")
                    },
                    Cell::time(vault.creation_date().map(timestamp)),
                    Cell::muted(vault.encryption_key_arn().unwrap_or_default()),
                ],
            )
            .opens(Kind::BackupRecoveryPoints, Scope::Vault(name.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub async fn recovery_points(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Vault(vault) = scope else {
        return Err(BackendError::Other(
            "recovery points belong to a vault".into(),
        ));
    };
    let output = client
        .list_recovery_points_by_backup_vault()
        .backup_vault_name(vault)
        .max_results(1000)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut points: Vec<_> = output.recovery_points().iter().collect();
    points.sort_by_key(|point| std::cmp::Reverse(point.creation_date().map(timestamp)));
    let items = points
        .into_iter()
        .map(|point| {
            let name = resource(point.resource_name(), point.resource_arn());
            let status = point.status().map(|s| s.as_str()).unwrap_or_default();
            Item::new(
                point.recovery_point_arn().unwrap_or_default(),
                &name,
                vec![
                    Cell::text(&name),
                    Cell::muted(point.resource_type().unwrap_or_default()),
                    Cell::text(status).tone(state_tone(status)),
                    size(point.backup_size_in_bytes()),
                    Cell::time(point.creation_date().map(timestamp)),
                    Cell::time(
                        point
                            .calculated_lifecycle()
                            .and_then(|lifecycle| lifecycle.delete_at())
                            .map(timestamp),
                    ),
                ],
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

/// The backup jobs of the last 30 days, the newest first.
pub async fn jobs(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_backup_jobs()
        .max_results(1000)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut jobs: Vec<_> = output.backup_jobs().iter().collect();
    jobs.sort_by_key(|job| std::cmp::Reverse(job.creation_date().map(timestamp)));
    let items = jobs
        .into_iter()
        .map(|job| {
            let name = resource(job.resource_name(), job.resource_arn());
            let state = job.state().map(|s| s.as_str()).unwrap_or_default();
            Item::new(
                job.backup_job_id().unwrap_or_default(),
                &name,
                vec![
                    Cell::time(job.creation_date().map(timestamp)),
                    Cell::text(&name),
                    Cell::muted(job.resource_type().unwrap_or_default()),
                    Cell::text(state).tone(state_tone(state)),
                    size(job.backup_size_in_bytes()),
                    Cell::muted(job.backup_vault_name().unwrap_or_default()),
                    Cell::muted(job.status_message().unwrap_or_default()),
                ],
            )
            .state(state)
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match (kind, scope) {
        (Kind::BackupVaults, _) => {
            let vault = client
                .describe_backup_vault()
                .backup_vault_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let days = |value: Option<i64>| value.map(|days| format!("{days} days"));
            Ok(Details {
                sections: vec![
                    Section::new("Vault")
                        .field_opt("Name", vault.backup_vault_name())
                        .field(
                            "Recovery points",
                            vault.number_of_recovery_points().to_string(),
                        )
                        .field(
                            "Locked",
                            if vault.locked() == Some(true) {
                                "yes"
                            } else {
                                "no"
                            },
                        )
                        .field_opt("Keeps at least", days(vault.min_retention_days()))
                        .field_opt("Keeps at most", days(vault.max_retention_days()))
                        .field_opt("Encryption key", vault.encryption_key_arn())
                        .field("Created", when(vault.creation_date()))
                        .field_opt("ARN", vault.backup_vault_arn()),
                ],
            })
        }
        (Kind::BackupRecoveryPoints, Scope::Vault(vault)) => {
            let point = client
                .describe_recovery_point()
                .backup_vault_name(vault)
                .recovery_point_arn(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Details {
                sections: vec![
                    Section::new("Recovery point")
                        .field(
                            "Resource",
                            resource(point.resource_name(), point.resource_arn()),
                        )
                        .field_opt("Resource ARN", point.resource_arn())
                        .field_opt("Type", point.resource_type())
                        .field_opt("Status", point.status().map(|s| s.as_str().to_owned()))
                        .field_opt("Status message", point.status_message())
                        .field(
                            "Size",
                            point
                                .backup_size_in_bytes()
                                .map(|size| bytes(size.max(0) as u64))
                                .unwrap_or_default(),
                        )
                        .field("Created", when(point.creation_date()))
                        .field("Completed", when(point.completion_date()))
                        .field(
                            "Cold storage from",
                            when(
                                point
                                    .calculated_lifecycle()
                                    .and_then(|l| l.move_to_cold_storage_at()),
                            ),
                        )
                        .field(
                            "Deleted",
                            when(point.calculated_lifecycle().and_then(|l| l.delete_at())),
                        )
                        .field("Encrypted", if point.is_encrypted() { "yes" } else { "no" })
                        .field_opt("Vault", point.backup_vault_name())
                        .field_opt("Role", point.iam_role_arn())
                        .field_opt("ARN", point.recovery_point_arn()),
                ],
            })
        }
        (Kind::BackupJobs, _) => {
            let job = client
                .describe_backup_job()
                .backup_job_id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Details {
                sections: vec![
                    Section::new("Backup job")
                        .field_opt("ID", job.backup_job_id())
                        .field(
                            "Resource",
                            resource(job.resource_name(), job.resource_arn()),
                        )
                        .field_opt("Resource ARN", job.resource_arn())
                        .field_opt("Type", job.resource_type())
                        .field_opt("State", job.state().map(|s| s.as_str().to_owned()))
                        .field_opt("Message", job.status_message())
                        .field_opt("Done", job.percent_done().map(|p| format!("{p} %")))
                        .field(
                            "Size",
                            job.backup_size_in_bytes()
                                .map(|size| bytes(size.max(0) as u64))
                                .unwrap_or_default(),
                        )
                        .field("Created", when(job.creation_date()))
                        .field("Completed", when(job.completion_date()))
                        .field_opt("Vault", job.backup_vault_name())
                        .field_opt("Recovery point", job.recovery_point_arn())
                        .field_opt("Role", job.iam_role_arn())
                        .field_opt("Plan", job.created_by().and_then(|by| by.backup_plan_id())),
                ],
            })
        }
        _ => Err(BackendError::Other(format!(
            "{kind:?} is no AWS Backup kind"
        ))),
    }
}

/// Backs up the resource of a recovery point or job again, into the same vault with the same role.
pub async fn act(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    action: Action,
    errors: &Errors,
) -> Result<Outcome> {
    let (vault, resource_arn, role) = match (kind, scope, action) {
        (Kind::BackupRecoveryPoints, Scope::Vault(vault), Action::BackupNow) => {
            let point = client
                .describe_recovery_point()
                .backup_vault_name(vault)
                .recovery_point_arn(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            (
                vault.clone(),
                point.resource_arn().map(ToOwned::to_owned),
                point.iam_role_arn().map(ToOwned::to_owned),
            )
        }
        (Kind::BackupJobs, _, Action::BackupNow) => {
            let job = client
                .describe_backup_job()
                .backup_job_id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            (
                job.backup_vault_name().unwrap_or_default().to_owned(),
                job.resource_arn().map(ToOwned::to_owned),
                job.iam_role_arn().map(ToOwned::to_owned),
            )
        }
        _ => {
            return Err(BackendError::Other(format!(
                "{action:?} is not possible for {kind:?}"
            )));
        }
    };
    let (Some(resource_arn), Some(role)) = (resource_arn, role) else {
        return Err(BackendError::Other(format!(
            "AWS Backup does not say which resource and role {} belongs to",
            item.name
        )));
    };
    let output = client
        .start_backup_job()
        .backup_vault_name(&vault)
        .resource_arn(&resource_arn)
        .iam_role_arn(role)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    Ok(Outcome::message(format!(
        "Backup of {} started as job {}: see :backup-jobs",
        item.name,
        output.backup_job_id().unwrap_or_default()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resources_are_named() {
        assert_eq!(resource(Some("shop-db"), Some("arn:…")), "shop-db");
        assert_eq!(
            resource(
                None,
                Some("arn:aws:ec2:eu-central-1:111122223333:volume/vol-0abc")
            ),
            "vol-0abc"
        );
        assert_eq!(
            resource(
                Some(""),
                Some("arn:aws:rds:eu-central-1:111122223333:db:shop-db")
            ),
            "shop-db"
        );
    }
}
