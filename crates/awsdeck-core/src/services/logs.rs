//! CloudWatch Logs: log groups, streams, events and Live Tail.

use aws_sdk_cloudwatchlogs::{
    Client,
    types::{OrderBy, StartLiveTailResponseStream},
};
use jiff::Timestamp;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::{bytes, input};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::{LogLine, Outcome},
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// The newest events of a group are found by reading forward from this far back.
pub const FIRST_READ_MINUTES: i64 = 30;
/// More than this many events in one read are cut at the start.
const MAX_EVENTS: usize = 3000;
/// The retention periods CloudWatch accepts, in days.
const RETENTION_DAYS: [i32; 22] = [
    1, 3, 5, 7, 14, 30, 60, 90, 120, 150, 180, 365, 400, 545, 731, 1096, 1827, 2192, 2557, 2922,
    3288, 3653,
];

fn millis(ms: Option<i64>) -> Option<Timestamp> {
    Timestamp::from_millisecond(ms?).ok()
}

pub async fn groups(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .describe_log_groups()
        .limit(50)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .log_groups()
        .iter()
        .map(|group| {
            let name = group.log_group_name().unwrap_or_default();
            #[allow(deprecated, reason = "stored_bytes is the only size AWS gives here")]
            let stored = group.stored_bytes().unwrap_or_default();
            let retention = group.retention_in_days();
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::number(bytes(stored.max(0) as u64), stored),
                    match retention {
                        Some(days) => Cell::number(format!("{days} days"), i64::from(days)),
                        None => Cell::text("never").tone(Tone::Warn),
                    },
                    Cell::muted(
                        group
                            .log_group_class()
                            .map(|c| c.as_str())
                            .unwrap_or("STANDARD"),
                    ),
                    Cell::time(millis(group.creation_time())),
                ],
            )
            .opens(Kind::LogStreams, Scope::LogGroup(name.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub async fn streams(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::LogGroup(group) = scope else {
        return Err(BackendError::Other("streams belong to a log group".into()));
    };
    let output = client
        .describe_log_streams()
        .log_group_name(group)
        .order_by(OrderBy::LastEventTime)
        .descending(true)
        .limit(50)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .log_streams()
        .iter()
        .map(|stream| {
            let name = stream.log_stream_name().unwrap_or_default();
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::time(millis(stream.last_event_timestamp())),
                    Cell::time(millis(stream.creation_time())),
                ],
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

/// Events of a group or one of its streams from `start` on, oldest first, at most the newest [`MAX_EVENTS`].
pub async fn events(
    client: &Client,
    group: &str,
    stream: Option<&str>,
    start: Timestamp,
    pattern: Option<&str>,
    errors: &Errors,
) -> Result<Vec<LogLine>> {
    let mut lines = Vec::new();
    let mut token = None;
    loop {
        let output = client
            .filter_log_events()
            .log_group_name(group)
            .set_log_stream_names(stream.map(|stream| vec![stream.to_owned()]))
            .start_time(start.as_millisecond())
            .set_filter_pattern(pattern.filter(|p| !p.is_empty()).map(ToOwned::to_owned))
            .set_next_token(token)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        lines.extend(output.events().iter().map(|event| LogLine {
            at: millis(event.timestamp()),
            text: event.message().unwrap_or_default().trim_end().to_owned(),
        }));
        if lines.len() > MAX_EVENTS {
            lines.drain(..lines.len() - MAX_EVENTS);
        }
        token = output.next_token().map(ToOwned::to_owned);
        if token.is_none() {
            break;
        }
    }
    lines.sort_by_key(|line| line.at);
    Ok(lines)
}

/// Starts a Live Tail session; events arrive on the receiver until it is dropped or the session ends (after at most
/// three hours).
pub async fn live_tail(
    client: &Client,
    group: &str,
    errors: &Errors,
) -> Result<UnboundedReceiver<std::result::Result<Vec<LogLine>, BackendError>>> {
    // Live Tail needs the ARN of the group
    let found = client
        .describe_log_groups()
        .log_group_name_prefix(group)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let arn = found
        .log_groups()
        .iter()
        .find(|candidate| candidate.log_group_name() == Some(group))
        .and_then(|candidate| candidate.log_group_arn())
        .ok_or_else(|| BackendError::Other(format!("log group {group} not found")))?
        .to_owned();
    let mut output = client
        .start_live_tail()
        .log_group_identifiers(arn)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let (sender, receiver) = unbounded_channel();
    let errors = *errors;
    tokio::spawn(async move {
        loop {
            let event = match output.response_stream.recv().await {
                Ok(Some(event)) => event,
                Ok(None) => {
                    let _ = sender.send(Err(BackendError::Other(
                        "the Live Tail session ended".into(),
                    )));
                    return;
                }
                Err(error) => {
                    let _ = sender.send(Err(errors.sdk(error)));
                    return;
                }
            };
            if let StartLiveTailResponseStream::SessionUpdate(update) = event {
                let lines: Vec<LogLine> = update
                    .session_results()
                    .iter()
                    .map(|event| LogLine {
                        at: millis(event.timestamp()),
                        text: event.message().unwrap_or_default().trim_end().to_owned(),
                    })
                    .collect();
                // nobody listens any more: the view was closed; dropping the stream ends the session
                if !lines.is_empty() && sender.send(Ok(lines)).is_err() {
                    return;
                }
            }
            if sender.is_closed() {
                return;
            }
        }
    });
    Ok(receiver)
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match (kind, scope) {
        (Kind::LogGroups, _) => {
            let output = client
                .describe_log_groups()
                .log_group_name_prefix(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let group = output
                .log_groups()
                .iter()
                .find(|group| group.log_group_name() == Some(item.id.as_str()))
                .ok_or_else(|| BackendError::Other(format!("log group {} not found", item.id)))?;
            #[allow(deprecated, reason = "stored_bytes is the only size AWS gives here")]
            let stored = group.stored_bytes().unwrap_or_default();
            Ok(Details {
                sections: vec![
                    Section::new("Log group")
                        .field_opt("Name", group.log_group_name())
                        .field_opt("ARN", group.log_group_arn())
                        .field("Stored", bytes(stored.max(0) as u64))
                        .field(
                            "Retention",
                            group
                                .retention_in_days()
                                .map_or("never expires".into(), |days| format!("{days} days")),
                        )
                        .field_opt(
                            "Class",
                            group.log_group_class().map(|c| c.as_str().to_owned()),
                        )
                        .field_opt("KMS key", group.kms_key_id())
                        .field_opt(
                            "Created",
                            millis(group.creation_time())
                                .map(|at| at.strftime("%Y-%m-%d %H:%M UTC").to_string()),
                        )
                        .field_opt(
                            "Metric filters",
                            group.metric_filter_count().map(|count| count.to_string()),
                        ),
                ],
            })
        }
        (Kind::LogStreams, Scope::LogGroup(group)) => Ok(Details {
            sections: vec![
                Section::new("Log stream")
                    .field("Group", group)
                    .field("Name", &item.id)
                    .field(
                        "Last event",
                        item.cells
                            .get(1)
                            .map(|cell| cell.text.clone())
                            .unwrap_or_default(),
                    )
                    .field(
                        "Created",
                        item.cells
                            .get(2)
                            .map(|cell| cell.text.clone())
                            .unwrap_or_default(),
                    ),
            ],
        }),
        _ => Err(BackendError::Other(format!(
            "{kind:?} is no CloudWatch Logs kind"
        ))),
    }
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
    match (kind, action, scope) {
        (Kind::LogGroups, Action::SetRetention, _) => {
            let days = input(inputs, 0, "Days")?;
            if days.eq_ignore_ascii_case("never") {
                client
                    .delete_retention_policy()
                    .log_group_name(&item.id)
                    .send()
                    .await
                    .map_err(|error| errors.sdk(error))?;
                return Ok(Outcome::message(format!(
                    "{}: events never expire",
                    item.name
                )));
            }
            let days: i32 = days
                .parse()
                .ok()
                .filter(|days| RETENTION_DAYS.contains(days))
                .ok_or_else(|| {
                    BackendError::Other(format!(
                        "{days} days: CloudWatch only takes {RETENTION_DAYS:?}"
                    ))
                })?;
            client
                .put_retention_policy()
                .log_group_name(&item.id)
                .retention_in_days(days)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "{}: events expire after {days} days",
                item.name
            )))
        }
        (Kind::LogGroups, Action::DeleteLogGroup, _) => {
            client
                .delete_log_group()
                .log_group_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Log group {} deleted", item.name)))
        }
        (Kind::LogStreams, Action::DeleteLogStream, Scope::LogGroup(group)) => {
            client
                .delete_log_stream()
                .log_group_name(group)
                .log_stream_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Log stream {} deleted",
                item.name
            )))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for {kind:?}"
        ))),
    }
}
