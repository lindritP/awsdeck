//! ECR: repositories, images, scan findings.

use aws_sdk_ecr::{
    Client,
    types::{FindingSeverity, ImageIdentifier},
};

use super::{bytes, timestamp};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

const SEVERITIES: [FindingSeverity; 5] = [
    FindingSeverity::Critical,
    FindingSeverity::High,
    FindingSeverity::Medium,
    FindingSeverity::Low,
    FindingSeverity::Informational,
];

pub async fn repositories(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .describe_repositories()
        .max_results(1000)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .repositories()
        .iter()
        .map(|repository| {
            let name = repository.repository_name().unwrap_or_default();
            let scan = repository
                .image_scanning_configuration()
                .is_some_and(|config| config.scan_on_push());
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::muted(repository.repository_uri().unwrap_or_default()),
                    if scan {
                        Cell::text("yes")
                    } else {
                        Cell::text("no").tone(Tone::Warn)
                    },
                    Cell::muted(
                        repository
                            .image_tag_mutability()
                            .map(|m| m.as_str().to_lowercase())
                            .unwrap_or_default(),
                    ),
                    Cell::time(repository.created_at().map(timestamp)),
                ],
            )
            .opens(Kind::EcrImages, Scope::Repository(name.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub async fn images(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Repository(repository) = scope else {
        return Err(BackendError::Other("images belong to a repository".into()));
    };
    let output = client
        .describe_images()
        .repository_name(repository)
        .max_results(1000)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut images: Vec<_> = output.image_details().iter().collect();
    images.sort_by_key(|image| std::cmp::Reverse(image.image_pushed_at().map(timestamp)));
    let items = images
        .into_iter()
        .map(|image| {
            let digest = image.image_digest().unwrap_or_default();
            let short = digest
                .trim_start_matches("sha256:")
                .chars()
                .take(12)
                .collect::<String>();
            let tags = image.image_tags().join(", ");
            let size = image.image_size_in_bytes().unwrap_or_default();
            let counts = image
                .image_scan_findings_summary()
                .and_then(|summary| summary.finding_severity_counts());
            let scan = match (
                counts,
                image.image_scan_status().and_then(|status| status.status()),
            ) {
                (Some(counts), _) if counts.values().any(|count| *count > 0) => {
                    let text = SEVERITIES
                        .iter()
                        .filter_map(|severity| {
                            counts.get(severity).map(|count| {
                                format!("{count} {}", severity.as_str().to_lowercase())
                            })
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let bad = counts.contains_key(&FindingSeverity::Critical)
                        || counts.contains_key(&FindingSeverity::High);
                    Cell::text(text).tone(if bad { Tone::Bad } else { Tone::Warn })
                }
                (Some(_), _) => Cell::text("no findings").tone(Tone::Good),
                (None, Some(status)) => Cell::muted(status.as_str().to_lowercase()),
                (None, None) => Cell::muted("not scanned"),
            };
            Item::new(
                digest,
                if tags.is_empty() {
                    format!("sha256:{short}")
                } else {
                    tags.clone()
                },
                vec![
                    if tags.is_empty() {
                        Cell::muted("<untagged>")
                    } else {
                        Cell::text(&tags)
                    },
                    Cell::muted(format!("sha256:{short}")),
                    Cell::number(bytes(size.max(0) as u64), size),
                    Cell::time(image.image_pushed_at().map(timestamp)),
                    Cell::time(image.last_recorded_pull_time().map(timestamp)),
                    scan,
                ],
            )
            // the first tag, for the pull command
            .state(image.image_tags().first().cloned().unwrap_or_default())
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
        (Kind::EcrRepositories, _) => {
            let output = client
                .describe_repositories()
                .repository_names(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let repository = output
                .repositories()
                .first()
                .ok_or_else(|| BackendError::Other(format!("repository {} not found", item.id)))?;
            Ok(Details {
                sections: vec![
                    Section::new("Repository")
                        .field_opt("Name", repository.repository_name())
                        .field_opt("URI", repository.repository_uri())
                        .field_opt("ARN", repository.repository_arn())
                        .field(
                            "Scan on push",
                            if repository
                                .image_scanning_configuration()
                                .is_some_and(|c| c.scan_on_push())
                            {
                                "yes"
                            } else {
                                "no"
                            },
                        )
                        .field_opt(
                            "Tags",
                            repository
                                .image_tag_mutability()
                                .map(|m| m.as_str().to_lowercase()),
                        )
                        .field_opt(
                            "Encryption",
                            repository
                                .encryption_configuration()
                                .map(|e| e.encryption_type().as_str().to_owned()),
                        ),
                ],
            })
        }
        (Kind::EcrImages, Scope::Repository(repository)) => {
            let output = client
                .describe_images()
                .repository_name(repository)
                .image_ids(ImageIdentifier::builder().image_digest(&item.id).build())
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let image = output
                .image_details()
                .first()
                .ok_or_else(|| BackendError::Other(format!("image {} not found", item.id)))?;
            Ok(Details {
                sections: vec![
                    Section::new("Image")
                        .field("Repository", repository)
                        .field("Tags", image.image_tags().join(", "))
                        .field_opt("Digest", image.image_digest())
                        .field(
                            "Size",
                            bytes(image.image_size_in_bytes().unwrap_or_default().max(0) as u64),
                        )
                        .field_opt("Media type", image.image_manifest_media_type())
                        .field_opt("Artifact", image.artifact_media_type())
                        .field(
                            "Pushed",
                            image
                                .image_pushed_at()
                                .map(timestamp)
                                .map(|t| t.to_string())
                                .unwrap_or_default(),
                        )
                        .field(
                            "Last pull",
                            image
                                .last_recorded_pull_time()
                                .map(timestamp)
                                .map(|t| t.to_string())
                                .unwrap_or_default(),
                        )
                        .field_opt(
                            "Scan",
                            image
                                .image_scan_status()
                                .and_then(|status| status.status())
                                .map(|status| status.as_str().to_lowercase()),
                        ),
                ],
            })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no ECR kind"))),
    }
}

pub async fn act(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    action: Action,
    errors: &Errors,
) -> Result<Outcome> {
    let Scope::Repository(repository) = scope else {
        return Err(BackendError::Other(format!(
            "{action:?} is not possible for {kind:?}"
        )));
    };
    let image = ImageIdentifier::builder().image_digest(&item.id).build();
    match action {
        Action::ScanFindings => {
            let output = client
                .describe_image_scan_findings()
                .repository_name(repository)
                .image_id(image)
                .max_results(1000)
                .send()
                .await;
            let output = match output {
                Ok(output) => output,
                Err(error)
                    if error
                        .as_service_error()
                        .is_some_and(|e| e.is_scan_not_found_exception()) =>
                {
                    return Ok(Outcome::message(format!(
                        "{} has no scan: multi-platform images are scanned per platform, see the untagged images",
                        item.name
                    )));
                }
                Err(error) => return Err(errors.sdk(error)),
            };
            let findings = output
                .image_scan_findings()
                .map(|findings| findings.findings().to_vec())
                .unwrap_or_default();
            let mut text = String::new();
            for severity in SEVERITIES {
                let found: Vec<_> = findings
                    .iter()
                    .filter(|f| f.severity() == Some(&severity))
                    .collect();
                if found.is_empty() {
                    continue;
                }
                text.push_str(&format!("{} ({})\n", severity.as_str(), found.len()));
                for finding in found {
                    text.push_str(&format!(
                        "  {}  {}\n",
                        finding.name().unwrap_or_default(),
                        finding
                            .description()
                            .unwrap_or_default()
                            .lines()
                            .next()
                            .unwrap_or_default()
                    ));
                }
                text.push('\n');
            }
            if text.is_empty() {
                text = "No findings.".into();
            }
            Ok(Outcome {
                message: format!("{} findings in {}", findings.len(), item.name),
                output: Some((format!("Scan findings · {}", item.name), text)),
                ..Outcome::default()
            })
        }
        Action::CopyPullCommand => {
            let output = client
                .describe_repositories()
                .repository_names(repository)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let uri = output
                .repositories()
                .first()
                .and_then(|repository| repository.repository_uri())
                .ok_or_else(|| BackendError::Other(format!("repository {repository} not found")))?;
            let reference = match item.state.as_deref() {
                Some(tag) if !tag.is_empty() => format!("{uri}:{tag}"),
                _ => format!("{uri}@{}", item.id),
            };
            Ok(Outcome {
                message: format!("Copied docker pull {reference}"),
                clipboard: Some(format!("docker pull {reference}")),
                ..Outcome::default()
            })
        }
        Action::DeleteImage => {
            let output = client
                .batch_delete_image()
                .repository_name(repository)
                .image_ids(image)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            if let Some(failure) = output.failures().first() {
                return Err(BackendError::Other(format!(
                    "{}: {}",
                    failure
                        .failure_code()
                        .map(|c| c.as_str())
                        .unwrap_or("failed"),
                    failure.failure_reason().unwrap_or_default()
                )));
            }
            Ok(Outcome::message(format!("Image {} deleted", item.name)))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for {kind:?}"
        ))),
    }
}
