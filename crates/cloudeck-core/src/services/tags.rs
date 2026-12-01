//! Tags across services, from the Resource Groups Tagging API (free of charge): keys, values, and the resources
//! with a tag, each leading to its own list.

use aws_sdk_resourcegroupstagging::{Client, types::TagFilter};

use crate::{
    backend::BackendError,
    errors::Errors,
    resource::{Cell, Item, Kind, Page, Scope, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

pub async fn keys(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .get_tag_keys()
        .set_pagination_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut keys: Vec<&String> = output.tag_keys().iter().collect();
    keys.sort_by_key(|key| key.to_lowercase());
    Ok(Page {
        items: keys.into_iter().map(|key| key_item(key)).collect(),
        next: next(output.pagination_token()),
    })
}

pub fn key_item(key: &str) -> Item {
    let cell = if key.starts_with("aws:") {
        Cell::muted(key)
    } else {
        Cell::text(key)
    };
    Item::new(key, key, vec![cell]).opens(Kind::TagValues, Scope::TagKey(key.to_owned()))
}

pub async fn values(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::TagKey(key) = scope else {
        return Err(BackendError::Other("values belong to a tag key".into()));
    };
    let output = client
        .get_tag_values()
        .key(key)
        .set_pagination_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut values: Vec<&String> = output.tag_values().iter().collect();
    values.sort_by_key(|value| value.to_lowercase());
    Ok(Page {
        items: values
            .into_iter()
            .map(|value| value_item(key, value))
            .collect(),
        next: next(output.pagination_token()),
    })
}

pub fn value_item(key: &str, value: &str) -> Item {
    Item::new(value, value, vec![Cell::text(value)]).opens(
        Kind::TaggedResources,
        Scope::Tag {
            key: key.to_owned(),
            value: Some(value.to_owned()),
        },
    )
}

/// The API ends its pages with an empty token.
fn next(token: Option<&str>) -> Option<String> {
    token
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
}

pub async fn resources(
    client: &Client,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Tag { key, value } = scope else {
        return Err(BackendError::Other("resources are found by a tag".into()));
    };
    let filter = TagFilter::builder()
        .key(key)
        .set_values(value.clone().map(|value| vec![value]))
        .build();
    let output = client
        .get_resources()
        .tag_filters(filter)
        .resources_per_page(100)
        .set_pagination_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut items: Vec<Item> = output
        .resource_tag_mapping_list()
        .iter()
        .filter_map(|mapping| {
            let tag = |wanted: &str| {
                mapping
                    .tags()
                    .iter()
                    .find(|tag| tag.key() == wanted)
                    .map(|tag| tag.value())
            };
            Some(resource_item(
                mapping.resource_arn()?,
                tag("Name"),
                tag(key).unwrap_or_default(),
            ))
        })
        .collect();
    items.sort_by(|a, b| {
        a.cells[1]
            .sort
            .cmp(&b.cells[1].sort)
            .then(a.cells[0].sort.cmp(&b.cells[0].sort))
    });
    Ok(Page {
        items,
        next: next(output.pagination_token()),
    })
}

/// A resource with a tag: its name, service, type, the tag's value and its ARN; Enter leads to its own list.
pub fn resource_item(arn: &str, name: Option<&str>, value: &str) -> Item {
    let parts = Arn::parse(arn);
    let place = locate(arn);
    let id = place
        .as_ref()
        .map(|(_, _, id)| id.clone())
        .unwrap_or_else(|| parts.id.to_owned());
    let name = name
        .filter(|name| !name.is_empty())
        .unwrap_or(&id)
        .to_owned();
    let mut item = Item::new(
        arn,
        &name,
        vec![
            Cell::text(&name),
            Cell::text(parts.service),
            Cell::muted(parts.kind),
            Cell::text(value).tone(Tone::Accent),
            Cell::muted(arn),
        ],
    )
    // what the list it leads to is filtered by
    .state(&id);
    if let Some((kind, scope, _)) = place {
        item = item.opens(kind, scope);
    }
    item
}

/// The parts of an ARN: `arn:aws:ec2:eu-central-1:111122223333:instance/i-0abc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arn<'a> {
    pub service: &'a str,
    pub region: &'a str,
    pub account: &'a str,
    /// `instance`, `function`, `db`; empty for S3 buckets.
    pub kind: &'a str,
    /// What follows the type: `i-0abc`, `shop-db`, `cluster-name/service-name`.
    pub id: &'a str,
}

impl<'a> Arn<'a> {
    pub fn parse(arn: &'a str) -> Self {
        let mut parts = arn.splitn(6, ':');
        let _ = (parts.next(), parts.next());
        let service = parts.next().unwrap_or_default();
        let region = parts.next().unwrap_or_default();
        let account = parts.next().unwrap_or_default();
        let resource = parts.next().unwrap_or_default();
        let (kind, id) = match resource.find(['/', ':']) {
            Some(at) if service != "s3" => (&resource[..at], &resource[at + 1..]),
            _ => ("", resource),
        };
        Self {
            service,
            region,
            account,
            kind,
            id,
        }
    }
}

/// The list a resource is in, the scope of that list and what to filter it by.
pub fn locate(arn: &str) -> Option<(Kind, Scope, String)> {
    let arn_parts = Arn::parse(arn);
    let Arn {
        service, kind, id, ..
    } = arn_parts;
    let last = id.rsplit('/').next().unwrap_or(id);
    let region = || Scope::Region;
    Some(match (service, kind) {
        ("ec2", "instance") => (Kind::Ec2Instances, region(), id.into()),
        ("ec2", "volume") => (Kind::Ec2Volumes, region(), id.into()),
        ("ec2", "security-group") => (Kind::Ec2SecurityGroups, region(), id.into()),
        ("ec2", "elastic-ip") => (Kind::Ec2Addresses, region(), id.into()),
        ("s3", "") if !id.contains('/') => (Kind::S3Buckets, region(), id.into()),
        ("lambda", "function") => (
            Kind::LambdaFunctions,
            region(),
            id.split(':').next().unwrap_or(id).into(),
        ),
        ("logs", "log-group") => (Kind::LogGroups, region(), id.trim_end_matches(":*").into()),
        ("ecr", "repository") => (Kind::EcrRepositories, region(), id.into()),
        // `parameter/app/key` is the parameter `/app/key`
        ("ssm", "parameter") if id.contains('/') => {
            (Kind::SsmParameters, region(), format!("/{id}"))
        }
        ("ssm", "parameter") => (Kind::SsmParameters, region(), id.into()),
        ("ssm", "document") => (Kind::SsmDocuments, region(), id.into()),
        ("iam", "user") => (Kind::IamUsers, region(), last.into()),
        ("iam", "role") => (Kind::IamRoles, region(), last.into()),
        ("iam", "policy") => (Kind::IamPolicies, region(), last.into()),
        ("rds", "db") => (Kind::RdsInstances, region(), id.into()),
        ("ecs", "cluster") => (Kind::EcsClusters, region(), id.into()),
        ("ecs", "service") => {
            let (cluster, service) = id.split_once('/')?;
            let cluster = format!(
                "arn:aws:ecs:{}:{}:cluster/{cluster}",
                arn_parts.region, arn_parts.account
            );
            (Kind::EcsServices, Scope::Cluster(cluster), service.into())
        }
        ("route53", "hostedzone") => (Kind::Route53Zones, region(), id.into()),
        ("backup", "backup-vault") => (Kind::BackupVaults, region(), id.into()),
        ("dynamodb", "table") => (
            Kind::DynamoTables,
            region(),
            id.split('/').next().unwrap_or(id).into(),
        ),
        // queues and topics have no type in their ARN
        ("sqs", "") => (Kind::SqsQueues, region(), id.into()),
        ("sns", "") => (Kind::SnsTopics, region(), id.into()),
        ("eks", "cluster") => (Kind::EksClusters, region(), id.into()),
        // `app/shop-alb/50dc6c495c0c9188`
        ("elasticloadbalancing", "loadbalancer") => (
            Kind::LoadBalancers,
            region(),
            id.split('/').nth(1).unwrap_or(id).into(),
        ),
        ("secretsmanager", "secret") => (Kind::Secrets, region(), secret_name(id).into()),
        ("cloudfront", "distribution") => (Kind::Distributions, region(), id.into()),
        _ => return None,
    })
}

/// Secrets Manager adds a hyphen and six random characters to the name in the ARN: `shop/db-a1B2c3` → `shop/db`.
fn secret_name(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((name, suffix))
            if suffix.len() == 6 && suffix.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            name
        }
        _ => id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arns_in_their_parts() {
        let arn = Arn::parse("arn:aws:ec2:eu-central-1:111122223333:instance/i-0abc");
        assert_eq!(
            (arn.service, arn.region, arn.account, arn.kind, arn.id),
            ("ec2", "eu-central-1", "111122223333", "instance", "i-0abc")
        );
        let arn = Arn::parse("arn:aws:rds:eu-central-1:111122223333:db:shop-db");
        assert_eq!((arn.kind, arn.id), ("db", "shop-db"));
        let arn = Arn::parse("arn:aws:s3:::acme-shop-assets");
        assert_eq!((arn.kind, arn.id), ("", "acme-shop-assets"));
    }

    #[test]
    fn resources_lead_to_their_list() {
        let at = locate;
        assert_eq!(
            at("arn:aws:ec2:eu-central-1:111122223333:instance/i-0abc"),
            Some((Kind::Ec2Instances, Scope::Region, "i-0abc".into()))
        );
        assert_eq!(
            at("arn:aws:ssm:eu-central-1:111122223333:parameter/acme-shop/prod/SMTP_HOST")
                .unwrap()
                .2,
            "/acme-shop/prod/SMTP_HOST"
        );
        assert_eq!(
            at("arn:aws:logs:eu-central-1:111122223333:log-group:/shop/caddy:*")
                .unwrap()
                .2,
            "/shop/caddy"
        );
        assert_eq!(
            at("arn:aws:ecs:eu-central-1:111122223333:service/shop/shop-api"),
            Some((
                Kind::EcsServices,
                Scope::Cluster("arn:aws:ecs:eu-central-1:111122223333:cluster/shop".into()),
                "shop-api".into()
            ))
        );
        assert_eq!(
            at("arn:aws:iam::111122223333:role/service-role/backup")
                .unwrap()
                .2,
            "backup"
        );
        assert_eq!(
            at("arn:aws:sns:eu-central-1:111122223333:alerts"),
            Some((Kind::SnsTopics, Scope::Region, "alerts".into()))
        );
        assert_eq!(
            at("arn:aws:elasticloadbalancing:eu-central-1:111122223333:loadbalancer/app/shop-alb/50dc6c495c0c9188")
                .unwrap()
                .2,
            "shop-alb"
        );
        assert_eq!(
            at("arn:aws:secretsmanager:eu-central-1:111122223333:secret:shop/db-password-a1B2c3")
                .unwrap()
                .2,
            "shop/db-password"
        );
        assert_eq!(
            at("arn:aws:cloudfront::111122223333:distribution/E2DEMO0000001").map(|place| place.0),
            Some(Kind::Distributions)
        );
        assert_eq!(
            at("arn:aws:kinesis:eu-central-1:111122223333:stream/events"),
            None
        );
    }

    #[test]
    fn a_resource_without_a_list_still_shows() {
        let item = resource_item(
            "arn:aws:kinesis:eu-central-1:111122223333:stream/events",
            None,
            "acme",
        );
        assert_eq!(item.name, "events");
        assert_eq!(item.open, None);
        let item = resource_item(
            "arn:aws:ec2:eu-central-1:111122223333:instance/i-0abc",
            Some("web"),
            "acme",
        );
        assert_eq!(item.name, "web");
        assert_eq!(item.state.as_deref(), Some("i-0abc"));
    }
}
