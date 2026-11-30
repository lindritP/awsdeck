//! S3: buckets, folders, objects and their versions.

use std::{path::PathBuf, time::Duration};

use aws_sdk_s3::{Client, presigning::PresigningConfig, primitives::ByteStream};

use super::{bytes, input, tags_section, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// Version pages continue after a key and a version ID; both go into one token.
const TOKEN_SEPARATOR: char = '\n';

fn file_name(key: &str) -> &str {
    key.trim_end_matches('/').rsplit('/').next().unwrap_or(key)
}

pub async fn buckets(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_buckets()
        .max_buckets(1000)
        .set_continuation_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .buckets()
        .iter()
        .map(|bucket| {
            let name = bucket.name().unwrap_or_default();
            let region = bucket.bucket_region().unwrap_or("us-east-1");
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::muted(region),
                    Cell::time(bucket.creation_date().map(timestamp)),
                ],
            )
            .opens(
                Kind::S3Objects,
                Scope::Folder {
                    bucket: name.to_owned(),
                    region: region.to_owned(),
                    prefix: String::new(),
                },
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output.continuation_token().map(ToOwned::to_owned),
    })
}

pub async fn objects(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Folder {
        bucket,
        region,
        prefix,
    } = scope
    else {
        return Err(BackendError::Other("objects belong to a bucket".into()));
    };
    let output = client
        .list_objects_v2()
        .bucket(bucket)
        .prefix(prefix)
        .delimiter("/")
        .max_keys(1000)
        .set_continuation_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let folders = output.common_prefixes().iter().filter_map(|folder| {
        let key = folder.prefix()?;
        let name = format!("{}/", file_name(key));
        Some(
            Item::new(
                key,
                &name,
                vec![
                    Cell::text(&name).tone(Tone::Accent),
                    Cell::empty(),
                    Cell::empty(),
                    Cell::empty(),
                ],
            )
            .opens(
                Kind::S3Objects,
                Scope::Folder {
                    bucket: bucket.clone(),
                    region: region.clone(),
                    prefix: key.to_owned(),
                },
            ),
        )
    });
    let files = output
        .contents()
        .iter()
        // the empty object some tools create for a folder
        .filter(|object| object.key() != Some(prefix.as_str()))
        .map(|object| {
            let key = object.key().unwrap_or_default();
            let size = object.size().unwrap_or_default();
            Item::new(
                key,
                file_name(key),
                vec![
                    Cell::text(file_name(key)),
                    Cell::number(bytes(size.max(0) as u64), size),
                    Cell::muted(
                        object
                            .storage_class()
                            .map(|c| c.as_str())
                            .unwrap_or_default(),
                    ),
                    Cell::time(object.last_modified().map(timestamp)),
                ],
            )
            .opens(
                Kind::S3Versions,
                Scope::Object {
                    bucket: bucket.clone(),
                    region: region.clone(),
                    key: key.to_owned(),
                },
            )
        });
    Ok(Page {
        items: folders.chain(files).collect(),
        next: output.next_continuation_token().map(ToOwned::to_owned),
    })
}

pub async fn versions(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Object { bucket, key, .. } = scope else {
        return Err(BackendError::Other("versions belong to an object".into()));
    };
    let (key_marker, version_marker) =
        match token.as_deref().and_then(|t| t.split_once(TOKEN_SEPARATOR)) {
            Some((key, version)) => (Some(key.to_owned()), Some(version.to_owned())),
            None => (None, None),
        };
    let output = client
        .list_object_versions()
        .bucket(bucket)
        .prefix(key)
        .max_keys(1000)
        .set_key_marker(key_marker)
        .set_version_id_marker(version_marker)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let name = file_name(key);
    let mut items: Vec<(Option<jiff::Timestamp>, Item)> = output
        .versions()
        .iter()
        .filter(|version| version.key() == Some(key.as_str()))
        .map(|version| {
            let id = version.version_id().unwrap_or("null");
            let latest = version.is_latest().unwrap_or_default();
            let size = version.size().unwrap_or_default();
            let at = version.last_modified().map(timestamp);
            let item = Item::new(
                id,
                name,
                vec![
                    Cell::text(id),
                    if latest {
                        Cell::text("latest").tone(Tone::Good)
                    } else {
                        Cell::empty()
                    },
                    Cell::number(bytes(size.max(0) as u64), size),
                    Cell::time(at),
                    Cell::muted(
                        version
                            .storage_class()
                            .map(|c| c.as_str())
                            .unwrap_or_default(),
                    ),
                ],
            )
            .state(if latest { "latest" } else { "older" });
            (at, item)
        })
        .collect();
    items.extend(
        output
            .delete_markers()
            .iter()
            .filter(|marker| marker.key() == Some(key.as_str()))
            .map(|marker| {
                let id = marker.version_id().unwrap_or("null");
                let at = marker.last_modified().map(timestamp);
                let item = Item::new(
                    id,
                    name,
                    vec![
                        Cell::text(id),
                        Cell::text("deleted").tone(Tone::Bad),
                        Cell::empty(),
                        Cell::time(at),
                        Cell::muted("delete marker"),
                    ],
                )
                .state("delete marker");
                (at, item)
            }),
    );
    items.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let next = match (output.next_key_marker(), output.next_version_id_marker()) {
        (Some(key), Some(version)) if output.is_truncated().unwrap_or_default() => {
            Some(format!("{key}{TOKEN_SEPARATOR}{version}"))
        }
        _ => None,
    };
    Ok(Page {
        items: items.into_iter().map(|(_, item)| item).collect(),
        next,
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
        (Kind::S3Buckets, _) => {
            let bucket = item.id.as_str();
            // each setting is its own request; one that is not set answers with an error
            let versioning = client.get_bucket_versioning().bucket(bucket).send().await;
            let encryption = client.get_bucket_encryption().bucket(bucket).send().await;
            let public = client.get_public_access_block().bucket(bucket).send().await;
            let tags = client.get_bucket_tagging().bucket(bucket).send().await;
            let versioning = match versioning {
                Ok(output) => output
                    .status()
                    .map_or("never enabled".to_owned(), |s| s.as_str().to_lowercase()),
                Err(error) => return Err(errors.sdk(error)),
            };
            let encryption = encryption
                .ok()
                .and_then(|output| {
                    let rule = output
                        .server_side_encryption_configuration()?
                        .rules()
                        .first()?;
                    let default = rule.apply_server_side_encryption_by_default()?;
                    Some(match default.kms_master_key_id() {
                        Some(key) => format!("{} ({key})", default.sse_algorithm().as_str()),
                        None => default.sse_algorithm().as_str().to_owned(),
                    })
                })
                .unwrap_or_else(|| "none".into());
            let public = match public
                .ok()
                .and_then(|output| output.public_access_block_configuration().cloned())
            {
                Some(block)
                    if block.block_public_acls().unwrap_or_default()
                        && block.ignore_public_acls().unwrap_or_default()
                        && block.block_public_policy().unwrap_or_default()
                        && block.restrict_public_buckets().unwrap_or_default() =>
                {
                    "all public access blocked".to_owned()
                }
                Some(_) => "partly blocked".to_owned(),
                None => "not blocked".to_owned(),
            };
            let tags = tags.ok().map(|output| {
                tags_section(
                    output
                        .tag_set()
                        .iter()
                        .map(|tag| (Some(tag.key()), Some(tag.value()))),
                )
            });
            let mut sections = vec![
                Section::new("Bucket")
                    .field("Name", bucket)
                    .field(
                        "Region",
                        item.cells
                            .get(1)
                            .map(|c| c.text.clone())
                            .unwrap_or_default(),
                    )
                    .field("Versioning", versioning)
                    .field("Encryption", encryption)
                    .field("Public access", public),
            ];
            sections.extend(tags);
            Ok(Details { sections })
        }
        (Kind::S3Objects, Scope::Folder { bucket, .. }) if item.id.ends_with('/') => Ok(Details {
            sections: vec![
                Section::new("Folder")
                    .field("Bucket", bucket)
                    .field("Prefix", &item.id),
            ],
        }),
        (Kind::S3Objects, Scope::Folder { bucket, .. }) => {
            head(client, bucket, &item.id, None, errors).await
        }
        (Kind::S3Versions, Scope::Object { bucket, key, .. }) => {
            if item.state.as_deref() == Some("delete marker") {
                return Ok(Details {
                    sections: vec![
                        Section::new("Delete marker")
                            .field("Key", key)
                            .field("Version", &item.id)
                            .field(
                                "Deleted",
                                item.cells
                                    .get(3)
                                    .map(|c| c.text.clone())
                                    .unwrap_or_default(),
                            ),
                    ],
                });
            }
            head(client, bucket, key, Some(&item.id), errors).await
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no S3 kind"))),
    }
}

async fn head(
    client: &Client,
    bucket: &str,
    key: &str,
    version: Option<&str>,
    errors: &Errors,
) -> Result<Details> {
    let output = client
        .head_object()
        .bucket(bucket)
        .key(key)
        .set_version_id(version.map(ToOwned::to_owned))
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut metadata = Section::new("Metadata");
    if let Some(entries) = output.metadata() {
        let mut entries: Vec<_> = entries
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        entries.sort();
        metadata.fields = entries;
    }
    Ok(Details {
        sections: vec![
            Section::new("Object")
                .field("Bucket", bucket)
                .field("Key", key)
                .field_opt("Version", output.version_id())
                .field(
                    "Size",
                    bytes(output.content_length().unwrap_or_default().max(0) as u64),
                )
                .field_opt("Content type", output.content_type())
                .field("Modified", when(output.last_modified()))
                .field_opt("ETag", output.e_tag())
                .field(
                    "Storage class",
                    output.storage_class().map_or("STANDARD", |c| c.as_str()),
                )
                .field_opt(
                    "Encryption",
                    output
                        .server_side_encryption()
                        .map(|e| e.as_str().to_owned()),
                )
                .field_opt("Cache control", output.cache_control())
                .field_opt("Restore", output.restore()),
            metadata,
        ],
    })
}

/// `~/x` → the home folder.
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// The key for a copy source: everything but `/` and unreserved characters percent-encoded.
fn encode_key(key: &str) -> String {
    let mut encoded = String::with_capacity(key.len());
    for byte in key.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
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
    // which bucket, key and version the item stands for
    let (bucket, key, version) = match (kind, scope) {
        (Kind::S3Buckets, _) => (item.id.clone(), String::new(), None),
        (Kind::S3Objects, Scope::Folder { bucket, .. }) => (bucket.clone(), item.id.clone(), None),
        (Kind::S3Versions, Scope::Object { bucket, key, .. }) => {
            (bucket.clone(), key.clone(), Some(item.id.clone()))
        }
        _ => {
            return Err(BackendError::Other(format!(
                "{action:?} is not possible for {kind:?}"
            )));
        }
    };
    match action {
        Action::Download => {
            let path = expand_home(input(inputs, 0, "Save as")?);
            if path.exists() {
                return Err(BackendError::Other(format!(
                    "{} exists already",
                    path.display()
                )));
            }
            let output = client
                .get_object()
                .bucket(&bucket)
                .key(&key)
                .set_version_id(version)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let io =
                |error: std::io::Error| BackendError::Other(format!("{}: {error}", path.display()));
            if let Some(dir) = path.parent() {
                tokio::fs::create_dir_all(dir).await.map_err(io)?;
            }
            let mut file = tokio::fs::File::create(&path).await.map_err(io)?;
            let mut body = output.body.into_async_read();
            let written = tokio::io::copy(&mut body, &mut file).await.map_err(io)?;
            Ok(Outcome::message(format!(
                "Saved {} ({})",
                path.display(),
                bytes(written)
            )))
        }
        Action::Upload => {
            let path = expand_home(input(inputs, 0, "File")?);
            let mut target = inputs
                .get(1)
                .map(|k| k.trim().to_owned())
                .unwrap_or_default();
            if target.is_empty() || target.ends_with('/') {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .ok_or_else(|| BackendError::Other(format!("{} is no file", path.display())))?;
                target.push_str(&name);
            }
            let body = ByteStream::from_path(&path)
                .await
                .map_err(|error| BackendError::Other(format!("{}: {error}", path.display())))?;
            client
                .put_object()
                .bucket(&bucket)
                .key(&target)
                .body(body)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Uploaded to s3://{bucket}/{target}"
            )))
        }
        Action::DeleteObject => {
            client
                .delete_object()
                .bucket(&bucket)
                .key(&key)
                .set_version_id(version.clone())
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(match version {
                Some(version) => format!("Version {version} of {} deleted", file_name(&key)),
                None => format!("{} deleted", file_name(&key)),
            }))
        }
        Action::RestoreVersion => {
            let version = version.ok_or_else(|| BackendError::Other("choose a version".into()))?;
            client
                .copy_object()
                .bucket(&bucket)
                .key(&key)
                .copy_source(format!("{bucket}/{}?versionId={version}", encode_key(&key)))
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Version {version} is the current one again"
            )))
        }
        Action::PresignedUrl => {
            let hours: u64 = input(inputs, 0, "Valid for")?
                .parse()
                .ok()
                .filter(|hours| (1..=168).contains(hours))
                .ok_or_else(|| BackendError::Other("valid for 1 to 168 hours".into()))?;
            let config = PresigningConfig::expires_in(Duration::from_secs(hours * 3600))
                .map_err(|error| BackendError::Other(error.to_string()))?;
            let request = client
                .get_object()
                .bucket(&bucket)
                .key(&key)
                .set_version_id(version)
                .presigned(config)
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome {
                message: format!(
                    "Presigned URL for {} copied, valid for {hours} h",
                    file_name(&key)
                ),
                clipboard: Some(request.uri().to_owned()),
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
    fn file_names() {
        assert_eq!(file_name("backups/db/a.dump"), "a.dump");
        assert_eq!(file_name("backups/db/"), "db");
        assert_eq!(file_name("top"), "top");
    }

    #[test]
    fn copy_sources_are_encoded() {
        assert_eq!(
            encode_key("docs/Rechnung 1 (ä).pdf"),
            "docs/Rechnung%201%20%28%C3%A4%29.pdf"
        );
    }

    #[test]
    fn home_is_expanded() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(expand_home("~/Downloads/a"), home.join("Downloads/a"));
        assert_eq!(expand_home("/tmp/a"), PathBuf::from("/tmp/a"));
    }
}
