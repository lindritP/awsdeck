//! CloudFront: distributions and their invalidations; invalidate paths. CloudFront is global: its API answers in
//! us-east-1 whatever the region.

use aws_sdk_cloudfront::{
    Client,
    types::{InvalidationBatch, Paths},
};
use jiff::Timestamp;

use super::{input, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

pub async fn distributions(
    client: &Client,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let output = client
        .list_distributions()
        .max_items(100)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let Some(list) = output.distribution_list() else {
        return Ok(Page::default());
    };
    let items = list
        .items()
        .iter()
        .map(|distribution| {
            let aliases: Vec<&str> = distribution
                .aliases()
                .map(|aliases| aliases.items().iter().map(String::as_str).collect())
                .unwrap_or_default();
            let origins: Vec<&str> = distribution
                .origins()
                .map(|origins| {
                    origins
                        .items()
                        .iter()
                        .map(|origin| origin.domain_name())
                        .collect()
                })
                .unwrap_or_default();
            distribution_item(
                distribution.id(),
                &aliases,
                distribution.domain_name(),
                &origins,
                distribution.status(),
                distribution.enabled(),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: list
            .is_truncated()
            .then(|| list.next_marker().map(ToOwned::to_owned))
            .flatten(),
    })
}

/// A distribution, called by its first alias, else its CloudFront domain.
pub fn distribution_item(
    id: &str,
    aliases: &[&str],
    domain: &str,
    origins: &[&str],
    status: &str,
    enabled: bool,
) -> Item {
    let name = aliases.first().copied().unwrap_or(domain);
    Item::new(
        id,
        name,
        vec![
            Cell::text(id),
            Cell::text(aliases.join(", ")),
            Cell::muted(domain),
            Cell::muted(origins.join(", ")),
            Cell::text(status).tone(if status == "Deployed" {
                Tone::Good
            } else {
                Tone::Accent
            }),
            if enabled {
                Cell::text("yes")
            } else {
                Cell::text("no").tone(Tone::Warn)
            },
        ],
    )
    .opens(Kind::Invalidations, Scope::Distribution(id.to_owned()))
}

pub async fn invalidations(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Distribution(distribution) = scope else {
        return Err(BackendError::Other(
            "invalidations belong to a distribution".into(),
        ));
    };
    let output = client
        .list_invalidations()
        .distribution_id(distribution)
        .max_items(100)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let Some(list) = output.invalidation_list() else {
        return Ok(Page::default());
    };
    let items = list
        .items()
        .iter()
        .map(|invalidation| {
            invalidation_item(
                invalidation.id(),
                invalidation.status(),
                Some(timestamp(invalidation.create_time())),
            )
        })
        .collect();
    Ok(Page {
        items,
        next: list
            .is_truncated()
            .then(|| list.next_marker().map(ToOwned::to_owned))
            .flatten(),
    })
}

pub fn invalidation_item(id: &str, status: &str, created: Option<Timestamp>) -> Item {
    Item::new(
        id,
        id,
        vec![
            Cell::text(id),
            Cell::text(status).tone(if status == "Completed" {
                Tone::Good
            } else {
                Tone::Accent
            }),
            Cell::time(created),
        ],
    )
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match (kind, scope) {
        (Kind::Distributions, _) => {
            let output = client
                .get_distribution()
                .id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let distribution = output.distribution().ok_or_else(|| {
                BackendError::Other(format!("distribution {} not found", item.id))
            })?;
            let config = distribution.distribution_config();
            let mut origins = Section::new("Origins");
            for origin in config
                .and_then(|config| config.origins())
                .map(|origins| origins.items())
                .unwrap_or_default()
            {
                origins = origins.field(
                    origin.id(),
                    format!(
                        "{}{}",
                        origin.domain_name(),
                        origin.origin_path().unwrap_or_default()
                    ),
                );
            }
            let mut behaviors = Section::new("Behaviors");
            if let Some(default) = config.and_then(|config| config.default_cache_behavior()) {
                behaviors = behaviors.field(
                    "Default (*)",
                    format!(
                        "{} · {}",
                        default.target_origin_id(),
                        default.viewer_protocol_policy().as_str()
                    ),
                );
            }
            for behavior in config
                .and_then(|config| config.cache_behaviors())
                .map(|behaviors| behaviors.items())
                .unwrap_or_default()
            {
                behaviors = behaviors.field(
                    behavior.path_pattern(),
                    format!(
                        "{} · {}",
                        behavior.target_origin_id(),
                        behavior.viewer_protocol_policy().as_str()
                    ),
                );
            }
            let certificate = config.and_then(|config| config.viewer_certificate());
            let logging = config
                .and_then(|config| config.logging())
                .filter(|logging| logging.enabled())
                .map(|logging| format!("{}/{}", logging.bucket(), logging.prefix()));
            Ok(Details {
                sections: vec![
                    Section::new("Distribution")
                        .field("ID", item.id.clone())
                        .field("ARN", distribution.arn())
                        .field("Domain", distribution.domain_name())
                        .field(
                            "Aliases",
                            config
                                .and_then(|config| config.aliases())
                                .map(|aliases| aliases.items().join(", "))
                                .unwrap_or_default(),
                        )
                        .field_opt("Comment", config.map(|config| config.comment()))
                        .field("Status", distribution.status())
                        .field(
                            "Enabled",
                            if config.is_some_and(|config| config.enabled()) {
                                "yes"
                            } else {
                                "no"
                            },
                        )
                        .field_opt(
                            "Price class",
                            config
                                .and_then(|config| config.price_class())
                                .map(|class| class.as_str().to_owned()),
                        )
                        .field_opt(
                            "HTTP version",
                            config
                                .and_then(|config| config.http_version())
                                .map(|version| version.as_str().to_owned()),
                        )
                        .field_opt(
                            "Root object",
                            config.and_then(|config| config.default_root_object()),
                        )
                        .field_opt("Web ACL", config.and_then(|config| config.web_acl_id()))
                        .field_opt("Logging", logging)
                        .field("Modified", when(Some(distribution.last_modified_time()))),
                    Section::new("Certificate")
                        .field_opt(
                            "ACM certificate",
                            certificate.and_then(|c| c.acm_certificate_arn()),
                        )
                        .field(
                            "Default certificate",
                            if certificate
                                .and_then(|c| c.cloud_front_default_certificate())
                                .unwrap_or_default()
                            {
                                "yes"
                            } else {
                                "no"
                            },
                        )
                        .field_opt(
                            "Minimum TLS",
                            certificate
                                .and_then(|c| c.minimum_protocol_version())
                                .map(|version| version.as_str().to_owned()),
                        ),
                    origins,
                    behaviors,
                ],
            })
        }
        (Kind::Invalidations, Scope::Distribution(distribution)) => {
            let output = client
                .get_invalidation()
                .distribution_id(distribution)
                .id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let invalidation = output.invalidation().ok_or_else(|| {
                BackendError::Other(format!("invalidation {} not found", item.id))
            })?;
            let batch = invalidation.invalidation_batch();
            Ok(Details {
                sections: vec![
                    Section::new("Invalidation")
                        .field("ID", invalidation.id())
                        .field("Status", invalidation.status())
                        .field("Created", when(Some(invalidation.create_time())))
                        .field_opt("Reference", batch.map(|batch| batch.caller_reference())),
                    Section::new("Paths").field(
                        "Paths",
                        batch
                            .and_then(|batch| batch.paths())
                            .map(|paths| paths.items().join("\n"))
                            .unwrap_or_default(),
                    ),
                ],
            })
        }
        _ => Err(BackendError::Other(format!(
            "{kind:?} is no CloudFront kind"
        ))),
    }
}

/// `/* /index.html` → the paths, each starting with a slash.
pub fn paths(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|path| {
            if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("/{path}")
            }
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
        Action::CreateInvalidation => {
            let paths = paths(input(inputs, 0, "Paths")?);
            let count = paths.len();
            let build = |error: aws_sdk_cloudfront::error::BuildError| {
                BackendError::Other(error.to_string())
            };
            let batch = InvalidationBatch::builder()
                .paths(
                    Paths::builder()
                        .quantity(count as i32)
                        .set_items(Some(paths))
                        .build()
                        .map_err(build)?,
                )
                .caller_reference(format!("cloudeck-{}", Timestamp::now().as_millisecond()))
                .build()
                .map_err(build)?;
            let output = client
                .create_invalidation()
                .distribution_id(&item.id)
                .invalidation_batch(batch)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "Invalidation {} of {count} path{} started for {}",
                output
                    .invalidation()
                    .map(|invalidation| invalidation.id())
                    .unwrap_or_default(),
                if count == 1 { "" } else { "s" },
                item.name
            )))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for CloudFront"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_start_with_a_slash() {
        assert_eq!(
            paths("/* index.html  /img/a.png"),
            ["/*", "/index.html", "/img/a.png"]
        );
        let item = distribution_item("E1ABC", &[], "d111.cloudfront.net", &[], "Deployed", true);
        assert_eq!(item.name, "d111.cloudfront.net");
    }
}
