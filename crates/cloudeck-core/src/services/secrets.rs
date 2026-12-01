//! Secrets Manager: secrets without their values; a value is read only when asked for (`v` shows it, `c` copies it),
//! like a SecureString parameter.

use aws_sdk_secretsmanager::Client;
use jiff::Timestamp;

use super::{input, pretty_json, tags_section, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Page, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

pub async fn secrets(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_secrets()
        .max_results(100)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .secret_list()
        .iter()
        .map(|secret| {
            secret_item(
                secret.arn().unwrap_or_default(),
                secret.name().unwrap_or_default(),
                secret.rotation_enabled().unwrap_or_default(),
                secret.last_changed_date().map(timestamp),
                secret.last_accessed_date().map(timestamp),
                secret.description().unwrap_or_default(),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub fn secret_item(
    arn: &str,
    name: &str,
    rotation: bool,
    changed: Option<Timestamp>,
    accessed: Option<Timestamp>,
    description: &str,
) -> Item {
    Item::new(
        arn,
        name,
        vec![
            Cell::text(name),
            if rotation {
                Cell::text("on").tone(Tone::Good)
            } else {
                Cell::muted("off")
            },
            Cell::time(changed),
            Cell::time(accessed),
            Cell::muted(description),
        ],
    )
    .state(if rotation { "rotating" } else { "" })
}

pub async fn describe(client: &Client, item: &Item, errors: &Errors) -> Result<Details> {
    let secret = client
        .describe_secret()
        .secret_id(&item.id)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let rules = secret.rotation_rules();
    let mut versions: Vec<String> = secret
        .version_ids_to_stages()
        .into_iter()
        .flatten()
        .map(|(version, stages)| format!("{}: {}", stages.join(", "), version))
        .collect();
    versions.sort();
    Ok(Details {
        sections: vec![
            Section::new("Secret")
                .field_opt("Name", secret.name())
                .field_opt("ARN", secret.arn())
                .field_opt("Description", secret.description())
                .field("Value", "•••••••• (v shows it)")
                .field(
                    "Encryption key",
                    secret.kms_key_id().unwrap_or("aws/secretsmanager"),
                )
                .field_opt("Primary region", secret.primary_region())
                .field("Created", when(secret.created_date()))
                .field("Changed", when(secret.last_changed_date()))
                .field("Accessed", when(secret.last_accessed_date()))
                .field("Deletion planned", when(secret.deleted_date())),
            Section::new("Rotation")
                .field(
                    "Rotation",
                    if secret.rotation_enabled().unwrap_or_default() {
                        "on"
                    } else {
                        "off"
                    },
                )
                .field_opt("Function", secret.rotation_lambda_arn())
                .field_opt(
                    "Every",
                    rules
                        .and_then(|r| r.automatically_after_days())
                        .map(|days| super::duration(days * 86_400)),
                )
                .field_opt("Schedule", rules.and_then(|r| r.schedule_expression()))
                .field("Last rotated", when(secret.last_rotated_date()))
                .field("Next rotation", when(secret.next_rotation_date())),
            Section::new("Versions").field("Stages", versions.join("\n")),
            tags_section(secret.tags().iter().map(|tag| (tag.key(), tag.value()))),
        ],
    })
}

pub async fn act(
    client: &Client,
    item: &Item,
    action: Action,
    inputs: &[String],
    errors: &Errors,
) -> Result<Outcome> {
    match action {
        Action::ShowValue | Action::CopyValue => {
            let output = client
                .get_secret_value()
                .secret_id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let value = match (output.secret_string(), output.secret_binary()) {
                (Some(text), _) => pretty_json(text),
                (None, Some(binary)) => format!("binary, {} bytes", binary.as_ref().len()),
                (None, None) => String::new(),
            };
            Ok(if action == Action::ShowValue {
                Outcome {
                    message: format!("Value of {}", item.name),
                    output: Some((item.name.clone(), value)),
                    ..Outcome::default()
                }
            } else {
                Outcome {
                    message: format!("Value of {} copied", item.name),
                    clipboard: Some(value),
                    ..Outcome::default()
                }
            })
        }
        Action::PutValue => {
            let value = input(inputs, 0, "New value")?;
            let output = client
                .put_secret_value()
                .secret_id(&item.id)
                .secret_string(value)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "{} has a new version: {}",
                item.name,
                output.version_id().unwrap_or_default()
            )))
        }
        Action::RotateSecret => {
            client
                .rotate_secret()
                .secret_id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Rotating {}", item.name)))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for secrets"
        ))),
    }
}
