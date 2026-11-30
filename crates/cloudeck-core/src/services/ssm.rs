//! SSM: Parameter Store, documents and the Run Command history.

use std::collections::HashMap;

use aws_sdk_ssm::{Client, types::DocumentKeyValuesFilter};

use super::{input, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// The history has no order; this many of the newest invocations are shown.
const COMMANDS: usize = 300;

pub async fn parameters(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .describe_parameters()
        .max_results(50)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .parameters()
        .iter()
        .map(|parameter| {
            let name = parameter.name().unwrap_or_default();
            let kind = parameter.r#type().map(|t| t.as_str()).unwrap_or_default();
            let version = parameter.version();
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    if kind == "SecureString" {
                        Cell::text(kind).tone(Tone::Accent)
                    } else {
                        Cell::muted(kind)
                    },
                    Cell::number(version.to_string(), version),
                    Cell::muted(parameter.tier().map(|t| t.as_str()).unwrap_or_default()),
                    Cell::time(parameter.last_modified_date().map(timestamp)),
                ],
            )
            .state(kind)
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub async fn documents(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let owned = DocumentKeyValuesFilter::builder()
        .key("Owner")
        .values("Self")
        .build();
    let output = client
        .list_documents()
        .filters(owned)
        .max_results(50)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .document_identifiers()
        .iter()
        .map(|document| {
            let name = document.name().unwrap_or_default();
            let version = document.document_version().unwrap_or_default();
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::muted(
                        document
                            .document_type()
                            .map(|t| t.as_str())
                            .unwrap_or_default(),
                    ),
                    Cell::muted(
                        document
                            .document_format()
                            .map(|f| f.as_str())
                            .unwrap_or_default(),
                    ),
                    Cell::number(version, version.parse().unwrap_or_default()),
                    Cell::time(document.created_date().map(timestamp)),
                ],
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

/// The newest invocations of the history. Its pages come in no order, so all of them are read.
pub async fn commands(client: &Client, errors: &Errors) -> Result<Page> {
    let mut invocations = client
        .list_command_invocations()
        .into_paginator()
        .items()
        .send()
        .try_collect()
        .await
        .map_err(|error| errors.sdk(error))?;
    invocations.sort_by_key(|invocation| {
        std::cmp::Reverse(invocation.requested_date_time().map(timestamp))
    });
    invocations.truncate(COMMANDS);
    let items = invocations
        .iter()
        .map(|invocation| {
            let id = invocation.command_id().unwrap_or_default();
            let status = invocation.status().map(|s| s.as_str()).unwrap_or_default();
            let tone = match status {
                "Success" => Tone::Good,
                "Pending" | "InProgress" | "Delayed" => Tone::Accent,
                _ => Tone::Bad,
            };
            let instance = invocation.instance_id().unwrap_or_default();
            Item::new(
                id,
                invocation.document_name().unwrap_or(id),
                vec![
                    Cell::time(invocation.requested_date_time().map(timestamp)),
                    Cell::text(invocation.document_name().unwrap_or_default()),
                    Cell::muted(instance),
                    Cell::text(status).tone(tone),
                    Cell::muted(invocation.comment().unwrap_or_default()),
                ],
            )
            // the details need the instance too
            .state(instance)
        })
        .collect();
    Ok(Page { items, next: None })
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match kind {
        Kind::SsmParameters => {
            let output = client
                .get_parameter()
                .name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let parameter = output
                .parameter()
                .ok_or_else(|| BackendError::Other(format!("parameter {} not found", item.id)))?;
            let secure = parameter
                .r#type()
                .is_some_and(|t| t.as_str() == "SecureString");
            Ok(Details {
                sections: vec![
                    Section::new("Parameter")
                        .field_opt("Name", parameter.name())
                        .field_opt("Type", parameter.r#type().map(|t| t.as_str().to_owned()))
                        .field(
                            "Value",
                            if secure {
                                "•••••••• (v shows it)".to_owned()
                            } else {
                                parameter.value().unwrap_or_default().to_owned()
                            },
                        )
                        .field("Version", parameter.version().to_string())
                        .field_opt("Data type", parameter.data_type())
                        .field("Modified", when(parameter.last_modified_date()))
                        .field_opt("ARN", parameter.arn()),
                ],
            })
        }
        Kind::SsmDocuments => {
            let output = client
                .describe_document()
                .name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let document = output
                .document()
                .ok_or_else(|| BackendError::Other(format!("document {} not found", item.id)))?;
            let mut parameters = Section::new("Parameters");
            parameters.fields = document
                .parameters()
                .iter()
                .map(|parameter| {
                    let mut text = parameter
                        .r#type()
                        .map(|t| t.as_str().to_owned())
                        .unwrap_or_default();
                    if let Some(default) = parameter.default_value() {
                        text.push_str(&format!(", default {default:?}"));
                    }
                    if let Some(description) = parameter.description() {
                        text.push_str(&format!(" · {description}"));
                    }
                    (parameter.name().unwrap_or_default().to_owned(), text)
                })
                .collect();
            Ok(Details {
                sections: vec![
                    Section::new("Document")
                        .field_opt("Name", document.name())
                        .field_opt(
                            "Type",
                            document.document_type().map(|t| t.as_str().to_owned()),
                        )
                        .field_opt(
                            "Format",
                            document.document_format().map(|f| f.as_str().to_owned()),
                        )
                        .field_opt("Version", document.document_version())
                        .field_opt("Latest", document.latest_version())
                        .field_opt("Default", document.default_version())
                        .field_opt("Status", document.status().map(|s| s.as_str().to_owned()))
                        .field("Created", when(document.created_date()))
                        .field_opt("Description", document.description()),
                    parameters,
                ],
            })
        }
        Kind::SsmCommands => {
            let instance = item.state.as_deref().unwrap_or_default();
            let output = client
                .get_command_invocation()
                .command_id(&item.id)
                .instance_id(instance)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let mut out = Section::new("Output");
            let stdout = output
                .standard_output_content()
                .unwrap_or_default()
                .trim_end();
            let stderr = output
                .standard_error_content()
                .unwrap_or_default()
                .trim_end();
            if !stdout.is_empty() {
                out.fields.push(("stdout".into(), stdout.to_owned()));
            }
            if !stderr.is_empty() {
                out.fields.push(("stderr".into(), stderr.to_owned()));
            }
            Ok(Details {
                sections: vec![
                    Section::new("Command")
                        .field("ID", &item.id)
                        .field_opt("Document", output.document_name())
                        .field("Instance", instance)
                        .field_opt("Status", output.status().map(|s| s.as_str().to_owned()))
                        .field_opt("Details", output.status_details())
                        .field("Exit code", output.response_code().to_string())
                        .field_opt("Started", output.execution_start_date_time())
                        .field_opt("Ended", output.execution_end_date_time())
                        .field_opt("Comment", output.comment()),
                    out,
                ],
            })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no SSM kind"))),
    }
}

/// `Name=value; Other=value` → the parameters of a document.
pub fn parse_parameters(text: &str) -> Result<HashMap<String, Vec<String>>> {
    text.split(';')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) if !name.trim().is_empty() => {
                Ok((name.trim().to_owned(), vec![value.trim().to_owned()]))
            }
            _ => Err(BackendError::Other(format!(
                "{pair:?}: write parameters as Name=value; Other=value"
            ))),
        })
        .collect()
}

pub async fn act(
    client: &Client,
    kind: Kind,
    item: &Item,
    action: Action,
    inputs: &[String],
    errors: &Errors,
) -> Result<Outcome> {
    match (kind, action) {
        (Kind::SsmParameters, Action::ShowValue | Action::CopyValue) => {
            let output = client
                .get_parameter()
                .name(&item.id)
                .with_decryption(true)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let value = output
                .parameter()
                .and_then(|parameter| parameter.value())
                .unwrap_or_default()
                .to_owned();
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
        (Kind::SsmParameters, Action::PutValue) => {
            let value = input(inputs, 0, "New value")?;
            let output = client
                .put_parameter()
                .name(&item.id)
                .value(value)
                .overwrite(true)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "{} is now version {}",
                item.name,
                output.version()
            )))
        }
        (Kind::SsmParameters, Action::DeleteParameter) => {
            client
                .delete_parameter()
                .name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Parameter {} deleted", item.name)))
        }
        (Kind::SsmDocuments, Action::RunDocument) => {
            let instances: Vec<String> = input(inputs, 0, "Instance IDs")?
                .split(',')
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty())
                .collect();
            let parameters =
                parse_parameters(inputs.get(1).map(String::as_str).unwrap_or_default())?;
            let output = client
                .send_command()
                .document_name(&item.id)
                .set_instance_ids(Some(instances))
                .set_parameters((!parameters.is_empty()).then_some(parameters))
                .comment(inputs.get(2).map(|c| c.trim()).unwrap_or("cloudeck"))
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let id = output
                .command()
                .and_then(|command| command.command_id())
                .unwrap_or_default();
            Ok(Outcome::message(format!(
                "{} started as command {id}: see :commands",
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
    fn document_parameters() {
        let parameters = parse_parameters("ReleaseId=06a9078b; Mode = fast ;").unwrap();
        assert_eq!(parameters["ReleaseId"], ["06a9078b"]);
        assert_eq!(parameters["Mode"], ["fast"]);
        assert!(parse_parameters("").unwrap().is_empty());
        assert!(parse_parameters("no value").is_err());
        assert!(parse_parameters("=x").is_err());
    }
}
