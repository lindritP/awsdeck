//! DynamoDB: tables and their items. Items are read with Scan, 50 at a time; every page costs read capacity, so the
//! list is read again only on request. An item's ID is its key in DynamoDB JSON, as the AWS CLI takes it.

use std::collections::{BTreeMap, HashMap};

use aws_sdk_dynamodb::{Client, primitives::Blob, types::AttributeValue};
use jiff::Timestamp;
use serde_json::{Map, Value, json};

use super::{base64_decode, bytes, each, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;
type Attributes = HashMap<String, AttributeValue>;

const ITEMS_PER_PAGE: i32 = 50;
/// How much of the other attributes the list shows.
const PREVIEW: usize = 160;

pub async fn tables(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_tables()
        .limit(50)
        .set_exclusive_start_table_name(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let names = output.table_names().to_vec();
    let tables = each(names.clone(), |name| {
        let client = client.clone();
        async move {
            client
                .describe_table()
                .table_name(&name)
                .send()
                .await
                .ok()
                .and_then(|output| output.table().cloned())
        }
    })
    .await;
    let items = names
        .iter()
        .zip(tables)
        .map(|(name, table)| {
            let table = table.as_ref();
            table_item(
                name,
                table
                    .and_then(|t| t.table_status())
                    .map(|s| s.as_str())
                    .unwrap_or_default(),
                table.and_then(|t| t.item_count()),
                table.and_then(|t| t.table_size_bytes()),
                billing(
                    table
                        .and_then(|t| t.billing_mode_summary())
                        .and_then(|b| b.billing_mode())
                        .map(|m| m.as_str()),
                ),
                table.and_then(|t| t.creation_date_time()).map(timestamp),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.last_evaluated_table_name().map(ToOwned::to_owned),
    })
}

/// Tables created before on-demand existed have no billing summary: they are provisioned.
fn billing(mode: Option<&str>) -> &'static str {
    match mode {
        Some("PAY_PER_REQUEST") => "on demand",
        _ => "provisioned",
    }
}

pub fn table_item(
    name: &str,
    status: &str,
    items: Option<i64>,
    size: Option<i64>,
    billing: &str,
    created: Option<Timestamp>,
) -> Item {
    Item::new(
        name,
        name,
        vec![
            Cell::text(name),
            Cell::text(status).tone(match status {
                "ACTIVE" => Tone::Good,
                "CREATING" | "UPDATING" | "DELETING" | "ARCHIVING" => Tone::Accent,
                _ => Tone::Bad,
            }),
            match items {
                Some(count) => Cell::number(count.to_string(), count),
                None => Cell::empty(),
            },
            match size {
                Some(size) => Cell::number(bytes(size as u64), size),
                None => Cell::empty(),
            },
            Cell::muted(billing),
            Cell::time(created),
        ],
    )
    .opens(Kind::DynamoItems, Scope::Table(name.to_owned()))
}

/// The names of the partition key and, if there is one, the sort key.
async fn key_names(client: &Client, table: &str, errors: &Errors) -> Result<Vec<String>> {
    let output = client
        .describe_table()
        .table_name(table)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut keys: Vec<(bool, String)> = output
        .table()
        .map(|table| {
            table
                .key_schema()
                .iter()
                .map(|key| {
                    (
                        key.key_type().as_str() != "HASH",
                        key.attribute_name().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    keys.sort();
    Ok(keys.into_iter().map(|(_, name)| name).collect())
}

pub async fn items(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Table(table) = scope else {
        return Err(BackendError::Other("items belong to a table".into()));
    };
    let keys = key_names(client, table, errors).await?;
    let start = token.map(|token| key_from_json(&token)).transpose()?;
    let output = client
        .scan()
        .table_name(table)
        .limit(ITEMS_PER_PAGE)
        .set_exclusive_start_key(start)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .items()
        .iter()
        .map(|attributes| item_row(&keys, &plain_item(attributes)))
        .collect();
    Ok(Page {
        items,
        next: output.last_evaluated_key().map(key_to_json),
    })
}

/// A row for an item, from its attributes as plain JSON; `keys` are the names of its key attributes.
pub fn item_row(keys: &[String], attributes: &Map<String, Value>) -> Item {
    let text = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let key_text: Vec<String> = keys
        .iter()
        .filter_map(|key| attributes.get(key))
        .map(text)
        .collect();
    let key_text = key_text.join(" · ");
    let rest: Map<String, Value> = attributes
        .iter()
        .filter(|(name, _)| !keys.contains(name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let mut preview = Value::Object(rest).to_string();
    if preview.chars().count() > PREVIEW {
        preview = preview.chars().take(PREVIEW).collect::<String>() + "…";
    }
    let key: BTreeMap<&String, Value> = keys
        .iter()
        .filter_map(|name| Some((name, typed(attributes.get(name)?))))
        .collect();
    let mut item = Item::new(
        serde_json::to_string(&key).unwrap_or_default(),
        &key_text,
        vec![
            Cell::text(&key_text),
            Cell::number(attributes.len().to_string(), attributes.len() as i64),
            Cell::muted(preview),
        ],
    );
    item.raw = Some(Value::Object(attributes.clone()).to_string());
    item
}

/// The details of an item: every attribute, from what the list read.
pub fn item_details(item: &Item) -> Details {
    let attributes: Map<String, Value> = item
        .raw
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    let fields = attributes
        .iter()
        .map(|(name, value)| {
            let value = match value {
                Value::String(text) => text.clone(),
                other => serde_json::to_string_pretty(other).unwrap_or_default(),
            };
            (name.clone(), value)
        })
        .collect();
    Details {
        sections: vec![Section {
            title: "Item".into(),
            fields,
        }],
    }
}

pub fn plain_item(attributes: &Attributes) -> Map<String, Value> {
    attributes
        .iter()
        .map(|(name, value)| (name.clone(), plain(value)))
        .collect()
}

/// An attribute as plain JSON: `{"S": "x"}` → `"x"`, numbers as numbers, binary as base64.
pub fn plain(value: &AttributeValue) -> Value {
    match value {
        AttributeValue::S(text) => Value::String(text.clone()),
        AttributeValue::N(number) => number_value(number),
        AttributeValue::B(blob) => Value::String(base64_encode(blob.as_ref())),
        AttributeValue::Bool(value) => Value::Bool(*value),
        AttributeValue::Null(_) => Value::Null,
        AttributeValue::M(map) => Value::Object(plain_item(map)),
        AttributeValue::L(list) => Value::Array(list.iter().map(plain).collect()),
        AttributeValue::Ss(texts) => json!(texts),
        AttributeValue::Ns(numbers) => {
            Value::Array(numbers.iter().map(|n| number_value(n)).collect())
        }
        AttributeValue::Bs(blobs) => Value::Array(
            blobs
                .iter()
                .map(|blob| Value::String(base64_encode(blob.as_ref())))
                .collect(),
        ),
        _ => Value::Null,
    }
}

fn number_value(number: &str) -> Value {
    serde_json::from_str(number).unwrap_or_else(|_| Value::String(number.to_owned()))
}

/// A key attribute in DynamoDB JSON. Keys are strings, numbers or binary, which plain JSON keeps apart.
fn typed(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!({ "N": number.to_string() }),
        Value::String(text) => json!({ "S": text }),
        other => json!({ "S": other.to_string() }),
    }
}

/// Where Scan goes on, as the page token: the key in DynamoDB JSON.
fn key_to_json(key: &Attributes) -> String {
    let typed: BTreeMap<&String, Value> = key
        .iter()
        .map(|(name, value)| {
            let value = match value {
                AttributeValue::N(number) => json!({ "N": number }),
                AttributeValue::B(blob) => json!({ "B": base64_encode(blob.as_ref()) }),
                AttributeValue::S(text) => json!({ "S": text }),
                other => json!({ "S": plain(other).to_string() }),
            };
            (name, value)
        })
        .collect();
    serde_json::to_string(&typed).unwrap_or_default()
}

/// A key in DynamoDB JSON, as [`key_to_json`] and an item's ID write it.
pub fn key_from_json(text: &str) -> Result<Attributes> {
    let invalid = || BackendError::Other(format!("not a DynamoDB key: {text}"));
    let object: Map<String, Value> = serde_json::from_str(text).map_err(|_| invalid())?;
    object
        .into_iter()
        .map(|(name, value)| {
            let (kind, inner) = value
                .as_object()
                .and_then(|typed| typed.iter().next())
                .ok_or_else(invalid)?;
            let inner = inner.as_str().ok_or_else(invalid)?.to_owned();
            let value = match kind.as_str() {
                "S" => AttributeValue::S(inner),
                "N" => AttributeValue::N(inner),
                "B" => AttributeValue::B(Blob::new(base64_decode(&inner).ok_or_else(invalid)?)),
                _ => return Err(invalid()),
            };
            Ok((name, value))
        })
        .collect()
}

pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
        for position in 0..4 {
            if position <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * position) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    if kind == Kind::DynamoItems {
        return Ok(item_details(item));
    }
    let output = client
        .describe_table()
        .table_name(&item.id)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let table = output
        .table()
        .ok_or_else(|| BackendError::Other(format!("table {} not found", item.id)))?;
    let key_type = |name: &str| {
        table
            .attribute_definitions()
            .iter()
            .find(|definition| definition.attribute_name() == name)
            .map(|definition| definition.attribute_type().as_str().to_owned())
            .unwrap_or_default()
    };
    let mut keys = Section::new("Keys");
    for key in table.key_schema() {
        let label = if key.key_type().as_str() == "HASH" {
            "Partition key"
        } else {
            "Sort key"
        };
        keys = keys.field(
            label,
            format!(
                "{} ({})",
                key.attribute_name(),
                key_type(key.attribute_name())
            ),
        );
    }
    let mut indexes = Section::new("Indexes");
    let schema = |keys: &[aws_sdk_dynamodb::types::KeySchemaElement]| {
        keys.iter()
            .map(|key| key.attribute_name().to_owned())
            .collect::<Vec<_>>()
            .join(", ")
    };
    for index in table.global_secondary_indexes() {
        indexes = indexes.field(
            index.index_name().unwrap_or_default(),
            format!(
                "global: {} · {}",
                schema(index.key_schema()),
                index.index_status().map(|s| s.as_str()).unwrap_or_default()
            ),
        );
    }
    for index in table.local_secondary_indexes() {
        indexes = indexes.field(
            index.index_name().unwrap_or_default(),
            format!("local: {}", schema(index.key_schema())),
        );
    }
    let throughput = table.provisioned_throughput().and_then(|throughput| {
        let (read, write) = (
            throughput.read_capacity_units().unwrap_or_default(),
            throughput.write_capacity_units().unwrap_or_default(),
        );
        (read > 0 || write > 0).then(|| format!("{read} read, {write} write units"))
    });
    Ok(Details {
        sections: vec![
            Section::new("Table")
                .field("Name", item.id.clone())
                .field_opt("ARN", table.table_arn())
                .field_opt(
                    "Status",
                    table.table_status().map(|s| s.as_str().to_owned()),
                )
                .field_opt(
                    "Items",
                    table
                        .item_count()
                        .map(|count| format!("{count} (AWS updates it about every six hours)")),
                )
                .field_opt(
                    "Size",
                    table.table_size_bytes().map(|size| bytes(size as u64)),
                )
                .field(
                    "Billing",
                    billing(
                        table
                            .billing_mode_summary()
                            .and_then(|b| b.billing_mode())
                            .map(|m| m.as_str()),
                    ),
                )
                .field_opt("Capacity", throughput)
                .field_opt(
                    "Class",
                    table
                        .table_class_summary()
                        .and_then(|c| c.table_class())
                        .map(|c| c.as_str().to_owned()),
                )
                .field(
                    "Deletion protection",
                    if table.deletion_protection_enabled().unwrap_or_default() {
                        "on"
                    } else {
                        "off"
                    },
                )
                .field_opt(
                    "Stream",
                    table
                        .stream_specification()
                        .filter(|stream| stream.stream_enabled())
                        .and_then(|stream| stream.stream_view_type())
                        .map(|view| view.as_str().to_owned()),
                )
                .field("Created", when(table.creation_date_time())),
            keys,
            indexes,
        ],
    })
}

pub async fn act(
    client: &Client,
    scope: &Scope,
    item: &Item,
    action: Action,
    errors: &Errors,
) -> Result<Outcome> {
    match (scope, action) {
        (Scope::Table(table), Action::DeleteItem) => {
            client
                .delete_item()
                .table_name(table)
                .set_key(Some(key_from_json(&item.id)?))
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("{} deleted", item.name)))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for DynamoDB"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_as_plain_json() {
        let item: Attributes = HashMap::from([
            ("id".into(), AttributeValue::S("order-1".into())),
            ("total".into(), AttributeValue::N("19.90".into())),
            ("paid".into(), AttributeValue::Bool(true)),
            (
                "lines".into(),
                AttributeValue::L(vec![AttributeValue::N("2".into())]),
            ),
        ]);
        let plain = plain_item(&item);
        assert_eq!(plain["id"], "order-1");
        assert_eq!(plain["total"], json!(19.90));
        assert_eq!(plain["lines"], json!([2]));
        let row = item_row(&["id".into()], &plain);
        assert_eq!(row.name, "order-1");
        assert_eq!(row.id, r#"{"id":{"S":"order-1"}}"#);
        assert!(
            !row.cells[2].text.contains("order-1"),
            "the key is not in the preview"
        );
    }

    #[test]
    fn keys_go_to_json_and_back() {
        let key: Attributes = HashMap::from([
            ("pk".into(), AttributeValue::S("customer#7".into())),
            ("sk".into(), AttributeValue::N("42".into())),
        ]);
        let json = key_to_json(&key);
        assert_eq!(json, r#"{"pk":{"S":"customer#7"},"sk":{"N":"42"}}"#);
        assert_eq!(key_from_json(&json).unwrap(), key);
        assert!(key_from_json("{\"pk\":1}").is_err());
    }

    #[test]
    fn base64_both_ways() {
        for text in ["", "f", "fo", "foo", "hello world"] {
            let encoded = base64_encode(text.as_bytes());
            assert_eq!(base64_decode(&encoded).unwrap(), text.as_bytes());
        }
        assert_eq!(base64_encode(b"hello world"), "aGVsbG8gd29ybGQ=");
    }
}
