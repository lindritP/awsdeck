//! Lambda: functions, their versions and aliases, invoking them.

use std::collections::HashMap;

use aws_sdk_lambda::{Client, primitives::Blob, types::LogType};
use jiff::Timestamp;

use super::{base64_decode, bytes, input};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::{LogSource, Outcome},
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section},
};

type Result<T> = std::result::Result<T, BackendError>;

/// Lambda writes `2026-11-30T10:00:00.000+0000`, without the colon in the offset.
pub fn modified(text: Option<&str>) -> Option<Timestamp> {
    let text = text?;
    text.parse().ok().or_else(|| {
        let (time, offset) = text.split_at(text.len().checked_sub(5)?);
        format!("{time}{}:{}", &offset[..3], &offset[3..])
            .parse()
            .ok()
    })
}

/// The log group a function writes to unless its logging config says otherwise.
pub fn log_group(function: &str) -> String {
    format!("/aws/lambda/{function}")
}

pub async fn functions(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_functions()
        .max_items(50)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .functions()
        .iter()
        .map(|function| {
            let name = function.function_name().unwrap_or_default();
            let memory = i64::from(function.memory_size().unwrap_or_default());
            let timeout = i64::from(function.timeout().unwrap_or_default());
            let size = function.code_size();
            let group = function
                .logging_config()
                .and_then(|config| config.log_group())
                .map_or_else(|| log_group(name), ToOwned::to_owned);
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::muted(function.runtime().map(|r| r.as_str()).unwrap_or("image")),
                    Cell::number(format!("{memory} MB"), memory),
                    Cell::number(format!("{timeout} s"), timeout),
                    Cell::number(bytes(size.max(0) as u64), size),
                    Cell::time(modified(function.last_modified())),
                    Cell::muted(function.description().unwrap_or_default()),
                ],
            )
            .logs(LogSource::CloudWatch {
                group,
                stream: None,
            })
            .opens(Kind::LambdaVersions, Scope::Function(name.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_marker().map(ToOwned::to_owned),
    })
}

pub async fn versions(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Function(function) = scope else {
        return Err(BackendError::Other("versions belong to a function".into()));
    };
    let output = client
        .list_versions_by_function()
        .function_name(function)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let aliases = client
        .list_aliases()
        .function_name(function)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut by_version: HashMap<&str, Vec<&str>> = HashMap::new();
    for alias in aliases.aliases() {
        if let (Some(name), Some(version)) = (alias.name(), alias.function_version()) {
            by_version.entry(version).or_default().push(name);
        }
    }
    let mut items: Vec<Item> = output
        .versions()
        .iter()
        .map(|version| {
            let number = version.version().unwrap_or_default();
            let size = version.code_size();
            Item::new(
                number,
                format!("{function}:{number}"),
                vec![
                    Cell::text(number),
                    Cell::text(
                        by_version
                            .get(number)
                            .map(|names| names.join(", "))
                            .unwrap_or_default(),
                    ),
                    Cell::muted(version.description().unwrap_or_default()),
                    Cell::number(bytes(size.max(0) as u64), size),
                    Cell::time(modified(version.last_modified())),
                ],
            )
        })
        .collect();
    // newest first, $LATEST on top
    items.reverse();
    if let Some(position) = items.iter().position(|item| item.id == "$LATEST") {
        let latest = items.remove(position);
        items.insert(0, latest);
    }
    Ok(Page {
        items,
        next: output.next_marker().map(ToOwned::to_owned),
    })
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    let (function, qualifier) = match (kind, scope) {
        (Kind::LambdaVersions, Scope::Function(function)) => {
            (function.as_str(), Some(item.id.clone()))
        }
        _ => (item.id.as_str(), None),
    };
    let config = client
        .get_function_configuration()
        .function_name(function)
        .set_qualifier(qualifier)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut environment = Section::new("Environment (values hidden)");
    if let Some(variables) = config
        .environment()
        .and_then(|environment| environment.variables())
    {
        let mut names: Vec<&String> = variables.keys().collect();
        names.sort();
        environment.fields = names
            .into_iter()
            .map(|name| (name.clone(), "••••".into()))
            .collect();
    }
    Ok(Details {
        sections: vec![
            Section::new("Function")
                .field_opt("Name", config.function_name())
                .field_opt("ARN", config.function_arn())
                .field_opt("Version", config.version())
                .field(
                    "Runtime",
                    config.runtime().map_or("container image", |r| r.as_str()),
                )
                .field_opt("Handler", config.handler())
                .field(
                    "Architecture",
                    config
                        .architectures()
                        .iter()
                        .map(|a| a.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
                .field(
                    "Memory",
                    format!("{} MB", config.memory_size().unwrap_or_default()),
                )
                .field(
                    "Timeout",
                    format!("{} s", config.timeout().unwrap_or_default()),
                )
                .field("Code size", bytes(config.code_size().max(0) as u64))
                .field_opt("State", config.state().map(|s| s.as_str().to_owned()))
                .field_opt(
                    "Last update",
                    config.last_update_status().map(|s| s.as_str().to_owned()),
                )
                .field_opt("Modified", config.last_modified())
                .field_opt("Description", config.description()),
            Section::new("Access")
                .field_opt("Role", config.role())
                .field_opt(
                    "Log group",
                    config
                        .logging_config()
                        .and_then(|logging| logging.log_group()),
                )
                .field(
                    "Layers",
                    config
                        .layers()
                        .iter()
                        .filter_map(|layer| layer.arn())
                        .collect::<Vec<_>>()
                        .join(", "),
                )
                .field_opt(
                    "VPC",
                    config
                        .vpc_config()
                        .and_then(|vpc| vpc.vpc_id())
                        .filter(|id| !id.is_empty()),
                ),
            environment,
        ],
    })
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
    let (function, qualifier) = match (kind, scope) {
        (Kind::LambdaVersions, Scope::Function(function)) => {
            (function.clone(), Some(item.id.clone()))
        }
        _ => (item.id.clone(), None),
    };
    match action {
        Action::Invoke => {
            let payload = input(inputs, 0, "Payload")?;
            serde_json::from_str::<serde_json::Value>(payload)
                .map_err(|error| BackendError::Other(format!("the payload is no JSON: {error}")))?;
            let output = client
                .invoke()
                .function_name(&function)
                .set_qualifier(qualifier)
                .payload(Blob::new(payload.as_bytes()))
                .log_type(LogType::Tail)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let response = output
                .payload()
                .map(|payload| String::from_utf8_lossy(payload.as_ref()).into_owned())
                .unwrap_or_default();
            let response = serde_json::from_str::<serde_json::Value>(&response)
                .and_then(|value| serde_json::to_string_pretty(&value))
                .unwrap_or(response);
            let logs = output
                .log_result()
                .and_then(base64_decode)
                .map(|log| String::from_utf8_lossy(&log).into_owned())
                .unwrap_or_default();
            let status = match output.function_error() {
                Some(error) => format!("{} with error {error}", output.status_code()),
                None => output.status_code().to_string(),
            };
            let mut text = format!(
                "Status    {status}\nVersion   {}\n\nResponse\n{response}\n",
                output.executed_version().unwrap_or("?")
            );
            if !logs.is_empty() {
                text.push_str(&format!("\nLog (the last 4 KB)\n{logs}"));
            }
            Ok(Outcome {
                message: if output.function_error().is_some() {
                    format!("{function} failed: {status}")
                } else {
                    format!("{function} ran: status {status}")
                },
                output: Some((format!("Invoked {function}"), text)),
                ..Outcome::default()
            })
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
    fn lambda_times() {
        assert_eq!(
            modified(Some("2026-11-30T10:00:00.000+0000")).map(|t| t.to_string()),
            Some("2026-11-30T10:00:00Z".into())
        );
        assert_eq!(
            modified(Some("2026-11-30T10:00:00+01:00")).map(|t| t.to_string()),
            Some("2026-11-30T09:00:00Z".into())
        );
        assert_eq!(modified(Some("never")), None);
        assert_eq!(modified(None), None);
    }
}
