//! SQS: queues with their message counts; send a message, purge a queue. Messages are not read: receiving one hides
//! it from the consumers for a while and counts towards moving it to the dead-letter queue.

use std::collections::HashMap;

use aws_sdk_sqs::{Client, types::QueueAttributeName};
use jiff::Timestamp;

use super::{duration, each, input, pretty_json};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;
type Attributes = HashMap<QueueAttributeName, String>;

pub async fn queues(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_queues()
        .max_results(100)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let urls = output.queue_urls().to_vec();
    let attributes = each(urls.clone(), |url| {
        let client = client.clone();
        async move { attributes(&client, &url).await.unwrap_or_default() }
    })
    .await;
    let items = urls
        .iter()
        .zip(attributes)
        .map(|(url, attributes)| {
            let number = |name: QueueAttributeName| {
                attributes
                    .get(&name)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or_default()
            };
            queue_item(
                url,
                [
                    number(QueueAttributeName::ApproximateNumberOfMessages),
                    number(QueueAttributeName::ApproximateNumberOfMessagesNotVisible),
                    number(QueueAttributeName::ApproximateNumberOfMessagesDelayed),
                ],
                &dead_letter(&attributes),
                seconds(attributes.get(&QueueAttributeName::CreatedTimestamp)),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

async fn attributes(client: &Client, url: &str) -> std::result::Result<Attributes, String> {
    client
        .get_queue_attributes()
        .queue_url(url)
        .attribute_names(QueueAttributeName::All)
        .send()
        .await
        .map(|output| output.attributes().cloned().unwrap_or_default())
        .map_err(|error| error.to_string())
}

/// A queue: its URL is its ID; `counts` are the messages available, in flight and delayed.
pub fn queue_item(
    url: &str,
    counts: [i64; 3],
    dead_letter: &str,
    created: Option<Timestamp>,
) -> Item {
    let name = url.rsplit('/').next().unwrap_or(url);
    let fifo = name.ends_with(".fifo");
    let count = |value: i64, tone: Tone| {
        let cell = Cell::number(value.to_string(), value);
        if value > 0 {
            cell.tone(tone)
        } else {
            cell.tone(Tone::Muted)
        }
    };
    Item::new(
        url,
        name,
        vec![
            Cell::text(name),
            Cell::muted(if fifo { "FIFO" } else { "standard" }),
            count(counts[0], Tone::Accent),
            count(counts[1], Tone::Normal),
            count(counts[2], Tone::Normal),
            Cell::muted(dead_letter),
            Cell::time(created),
        ],
    )
    .state(if fifo { "FIFO" } else { "standard" })
}

/// The name of the dead-letter queue and after how many receives a message goes there.
fn dead_letter(attributes: &Attributes) -> String {
    let Some(policy) = attributes.get(&QueueAttributeName::RedrivePolicy) else {
        return String::new();
    };
    let Ok(policy) = serde_json::from_str::<serde_json::Value>(policy) else {
        return String::new();
    };
    let target = policy["deadLetterTargetArn"].as_str().unwrap_or_default();
    let name = target.rsplit(':').next().unwrap_or(target);
    match &policy["maxReceiveCount"] {
        serde_json::Value::Number(count) => format!("{name} after {count}"),
        serde_json::Value::String(count) => format!("{name} after {count}"),
        _ => name.to_owned(),
    }
}

/// Epoch seconds, as SQS gives its times.
fn seconds(value: Option<&String>) -> Option<Timestamp> {
    value
        .and_then(|value| value.parse().ok())
        .and_then(|seconds| Timestamp::from_second(seconds).ok())
}

pub async fn describe(client: &Client, item: &Item, errors: &Errors) -> Result<Details> {
    let output = client
        .get_queue_attributes()
        .queue_url(&item.id)
        .attribute_names(QueueAttributeName::All)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let attributes = output.attributes().cloned().unwrap_or_default();
    let get = |name: QueueAttributeName| attributes.get(&name).cloned().unwrap_or_default();
    let secs = |name: QueueAttributeName| {
        attributes
            .get(&name)
            .and_then(|value| value.parse().ok())
            .map(duration)
            .unwrap_or_default()
    };
    let time = |name: QueueAttributeName| {
        seconds(attributes.get(&name))
            .map(|at| at.strftime("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_default()
    };
    let encryption = match (
        attributes.get(&QueueAttributeName::KmsMasterKeyId),
        attributes.get(&QueueAttributeName::SqsManagedSseEnabled),
    ) {
        (Some(key), _) => format!("KMS: {key}"),
        (None, Some(enabled)) if enabled == "true" => "SQS-managed".to_owned(),
        _ => "none".to_owned(),
    };
    let mut sections = vec![
        Section::new("Queue")
            .field("Name", item.name.clone())
            .field("URL", item.id.clone())
            .field("ARN", get(QueueAttributeName::QueueArn))
            .field(
                "Type",
                if item.name.ends_with(".fifo") {
                    "FIFO"
                } else {
                    "standard"
                },
            )
            .field("Encryption", encryption)
            .field("Created", time(QueueAttributeName::CreatedTimestamp))
            .field("Modified", time(QueueAttributeName::LastModifiedTimestamp)),
        Section::new("Messages")
            .field(
                "Available",
                get(QueueAttributeName::ApproximateNumberOfMessages),
            )
            .field(
                "In flight",
                get(QueueAttributeName::ApproximateNumberOfMessagesNotVisible),
            )
            .field(
                "Delayed",
                get(QueueAttributeName::ApproximateNumberOfMessagesDelayed),
            )
            .field("Dead-letter queue", dead_letter(&attributes)),
        Section::new("Settings")
            .field(
                "Visibility timeout",
                secs(QueueAttributeName::VisibilityTimeout),
            )
            .field(
                "Retention",
                secs(QueueAttributeName::MessageRetentionPeriod),
            )
            .field("Delay", secs(QueueAttributeName::DelaySeconds))
            .field(
                "Long polling",
                secs(QueueAttributeName::ReceiveMessageWaitTimeSeconds),
            )
            .field(
                "Largest message",
                get(QueueAttributeName::MaximumMessageSize)
                    .parse::<u64>()
                    .map(super::bytes)
                    .unwrap_or_default(),
            ),
    ];
    if let Some(policy) = attributes.get(&QueueAttributeName::Policy) {
        sections.push(Section::new("Policy").field("Document", pretty_json(policy)));
    }
    Ok(Details { sections })
}

pub async fn act(
    client: &Client,
    item: &Item,
    action: Action,
    inputs: &[String],
    errors: &Errors,
) -> Result<Outcome> {
    match action {
        Action::SendMessage => {
            let body = input(inputs, 0, "Body")?;
            let mut request = client.send_message().queue_url(&item.id).message_body(body);
            if item.state.as_deref() == Some("FIFO") {
                // the queue may not deduplicate by content: an ID of its own for every message
                let group = inputs
                    .get(1)
                    .map(|group| group.trim())
                    .filter(|group| !group.is_empty())
                    .unwrap_or("cloudeck");
                request = request
                    .message_group_id(group)
                    .message_deduplication_id(Timestamp::now().as_nanosecond().to_string());
            }
            let output = request.send().await.map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Message {} sent to {}",
                output.message_id().unwrap_or_default(),
                item.name
            )))
        }
        Action::PurgeQueue => {
            client
                .purge_queue()
                .queue_url(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Purging {}: AWS takes up to a minute",
                item.name
            )))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for {:?}",
            Kind::SqsQueues
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_from_its_url() {
        let item = queue_item(
            "https://sqs.eu-central-1.amazonaws.com/111122223333/shop-orders.fifo",
            [3, 1, 0],
            "",
            None,
        );
        assert_eq!(item.name, "shop-orders.fifo");
        assert_eq!(item.state.as_deref(), Some("FIFO"));
        assert_eq!(item.cells[2].text, "3");
    }

    #[test]
    fn the_dead_letter_queue_with_its_count() {
        let attributes = HashMap::from([(
            QueueAttributeName::RedrivePolicy,
            r#"{"deadLetterTargetArn":"arn:aws:sqs:eu-central-1:111122223333:shop-orders-dlq","maxReceiveCount":5}"#
                .to_owned(),
        )]);
        assert_eq!(dead_letter(&attributes), "shop-orders-dlq after 5");
        assert_eq!(dead_letter(&HashMap::new()), "");
    }
}
