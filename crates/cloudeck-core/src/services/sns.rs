//! SNS: topics and their subscriptions; publish a message, unsubscribe.

use std::collections::HashMap;

use aws_sdk_sns::Client;
use jiff::Timestamp;

use super::{each, input, pretty_json};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// What SNS puts in place of the ARN of a subscription that is not confirmed yet.
const PENDING: &str = "PendingConfirmation";

pub async fn topics(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_topics()
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let arns: Vec<String> = output
        .topics()
        .iter()
        .filter_map(|topic| topic.topic_arn().map(ToOwned::to_owned))
        .collect();
    let attributes = each(arns.clone(), |arn| {
        let client = client.clone();
        async move {
            client
                .get_topic_attributes()
                .topic_arn(&arn)
                .send()
                .await
                .ok()
                .and_then(|output| output.attributes().cloned())
                .unwrap_or_default()
        }
    })
    .await;
    let items = arns
        .iter()
        .zip(attributes)
        .map(|(arn, attributes)| {
            let number = |name: &str| {
                attributes
                    .get(name)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or_default()
            };
            topic_item(
                arn,
                number("SubscriptionsConfirmed"),
                number("SubscriptionsPending"),
                attributes
                    .get("DisplayName")
                    .map(String::as_str)
                    .unwrap_or_default(),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub fn topic_item(arn: &str, confirmed: i64, pending: i64, display_name: &str) -> Item {
    let name = arn.rsplit(':').next().unwrap_or(arn);
    let fifo = name.ends_with(".fifo");
    Item::new(
        arn,
        name,
        vec![
            Cell::text(name),
            Cell::muted(if fifo { "FIFO" } else { "standard" }),
            Cell::number(confirmed.to_string(), confirmed),
            if pending > 0 {
                Cell::number(pending.to_string(), pending).tone(Tone::Warn)
            } else {
                Cell::number(pending.to_string(), pending).tone(Tone::Muted)
            },
            Cell::muted(display_name),
        ],
    )
    .opens(Kind::SnsSubscriptions, Scope::Topic(arn.to_owned()))
    .state(if fifo { "FIFO" } else { "standard" })
}

pub async fn subscriptions(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Topic(topic) = scope else {
        return Err(BackendError::Other(
            "subscriptions belong to a topic".into(),
        ));
    };
    let output = client
        .list_subscriptions_by_topic()
        .topic_arn(topic)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .subscriptions()
        .iter()
        .map(|subscription| {
            subscription_item(
                subscription.subscription_arn().unwrap_or_default(),
                subscription.protocol().unwrap_or_default(),
                subscription.endpoint().unwrap_or_default(),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub fn subscription_item(arn: &str, protocol: &str, endpoint: &str) -> Item {
    let pending = arn == PENDING;
    // pending ones have no ARN of their own
    let id = if pending {
        format!("{protocol} {endpoint}")
    } else {
        arn.to_owned()
    };
    Item::new(
        id,
        endpoint,
        vec![
            Cell::text(protocol),
            Cell::text(endpoint),
            if pending {
                Cell::text("pending").tone(Tone::Warn)
            } else {
                Cell::text("confirmed").tone(Tone::Good)
            },
        ],
    )
    .state(if pending { "pending" } else { "confirmed" })
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match kind {
        Kind::SnsTopics => {
            let output = client
                .get_topic_attributes()
                .topic_arn(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let attributes = output.attributes().cloned().unwrap_or_default();
            let get = |name: &str| attributes.get(name).cloned().unwrap_or_default();
            let mut sections = vec![
                Section::new("Topic")
                    .field("Name", item.name.clone())
                    .field("ARN", item.id.clone())
                    .field("Display name", get("DisplayName"))
                    .field(
                        "Type",
                        if get("FifoTopic") == "true" {
                            "FIFO"
                        } else {
                            "standard"
                        },
                    )
                    .field("Owner", get("Owner"))
                    .field("Encryption key", get("KmsMasterKeyId")),
                Section::new("Subscriptions")
                    .field("Confirmed", get("SubscriptionsConfirmed"))
                    .field("Pending", get("SubscriptionsPending"))
                    .field("Deleted", get("SubscriptionsDeleted")),
            ];
            sections.extend(documents(&attributes, &["Policy", "DeliveryPolicy"]));
            Ok(Details { sections })
        }
        Kind::SnsSubscriptions if item.state.as_deref() == Some("pending") => {
            Ok(super::cell_details(kind, item))
        }
        Kind::SnsSubscriptions => {
            let output = client
                .get_subscription_attributes()
                .subscription_arn(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let attributes = output.attributes().cloned().unwrap_or_default();
            let get = |name: &str| attributes.get(name).cloned().unwrap_or_default();
            let mut sections = vec![
                Section::new("Subscription")
                    .field("Protocol", get("Protocol"))
                    .field("Endpoint", get("Endpoint"))
                    .field("ARN", item.id.clone())
                    .field("Topic", get("TopicArn"))
                    .field("Owner", get("Owner"))
                    .field("Raw delivery", get("RawMessageDelivery"))
                    .field("Pending confirmation", get("PendingConfirmation")),
            ];
            sections.extend(documents(
                &attributes,
                &["FilterPolicy", "RedrivePolicy", "DeliveryPolicy"],
            ));
            Ok(Details { sections })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no SNS kind"))),
    }
}

/// The JSON attributes of a topic or subscription, each as a section of its own.
fn documents(attributes: &HashMap<String, String>, names: &[&str]) -> Vec<Section> {
    names
        .iter()
        .filter_map(|name| {
            let value = attributes.get(*name)?;
            Some(
                Section::new(&super::label(&name.to_uppercase()))
                    .field("Document", pretty_json(value)),
            )
        })
        .collect()
}

pub async fn act(
    client: &Client,
    item: &Item,
    action: Action,
    inputs: &[String],
    errors: &Errors,
) -> Result<Outcome> {
    match action {
        Action::Publish => {
            let message = input(inputs, 1, "Message")?;
            let subject = inputs
                .first()
                .map(|subject| subject.trim())
                .filter(|subject| !subject.is_empty());
            let mut request = client
                .publish()
                .topic_arn(&item.id)
                .message(message)
                .set_subject(subject.map(ToOwned::to_owned));
            if item.state.as_deref() == Some("FIFO") {
                request = request
                    .message_group_id("cloudeck")
                    .message_deduplication_id(Timestamp::now().as_nanosecond().to_string());
            }
            let output = request.send().await.map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Published {} to {}",
                output.message_id().unwrap_or_default(),
                item.name
            )))
        }
        Action::Unsubscribe => {
            client
                .unsubscribe()
                .subscription_arn(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("{} unsubscribed", item.name)))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for SNS"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_subscriptions_get_an_id_of_their_own() {
        let item = subscription_item(PENDING, "email", "ops@example.com");
        assert_eq!(item.id, "email ops@example.com");
        assert_eq!(item.state.as_deref(), Some("pending"));
        let topic = topic_item(
            "arn:aws:sns:eu-central-1:111122223333:shop-alerts",
            2,
            1,
            "",
        );
        assert_eq!(topic.name, "shop-alerts");
        assert!(topic.open.is_some());
    }
}
