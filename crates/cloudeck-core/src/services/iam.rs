//! IAM: users, roles, policies and their documents, access keys.

use aws_sdk_iam::{
    Client,
    types::{PolicyScopeType, StatusType},
};

use super::{input, pretty_json, tags_section, timestamp, url_decode, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::Outcome,
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

const AWS_MANAGED: &str = "arn:aws:iam::aws:policy/";

pub async fn users(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_users()
        .max_items(1000)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .users()
        .iter()
        .map(|user| {
            let name = user.user_name();
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::muted(user.user_id()),
                    Cell::time(user.password_last_used().map(timestamp)),
                    Cell::time(Some(timestamp(user.create_date()))),
                    Cell::muted(user.arn()),
                ],
            )
            .opens(Kind::IamAttachedPolicies, Scope::IamUser(name.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output
            .is_truncated()
            .then(|| output.marker().map(ToOwned::to_owned))
            .flatten(),
    })
}

pub async fn roles(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_roles()
        .max_items(1000)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .roles()
        .iter()
        .map(|role| {
            let name = role.role_name();
            let hours = role.max_session_duration().unwrap_or(3600) / 3600;
            Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::muted(role.path()),
                    Cell::number(format!("{hours} h"), hours.into()),
                    Cell::time(Some(timestamp(role.create_date()))),
                    Cell::muted(role.description().unwrap_or_default()),
                ],
            )
            .opens(Kind::IamAttachedPolicies, Scope::IamRole(name.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output
            .is_truncated()
            .then(|| output.marker().map(ToOwned::to_owned))
            .flatten(),
    })
}

/// The customer managed policies; the AWS managed ones show where they are attached.
pub async fn policies(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_policies()
        .scope(PolicyScopeType::Local)
        .max_items(1000)
        .set_marker(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = output
        .policies()
        .iter()
        .map(|policy| {
            let name = policy.policy_name().unwrap_or_default();
            let attached = policy.attachment_count().unwrap_or_default();
            let version = policy.default_version_id().unwrap_or_default();
            Item::new(
                policy.arn().unwrap_or(name),
                name,
                vec![
                    Cell::text(name),
                    if attached == 0 {
                        Cell::number("0", 0).tone(Tone::Muted)
                    } else {
                        Cell::number(attached.to_string(), attached.into())
                    },
                    Cell::number(
                        version,
                        version.trim_start_matches('v').parse().unwrap_or_default(),
                    ),
                    Cell::time(policy.update_date().map(timestamp)),
                    Cell::muted(policy.arn().unwrap_or_default()),
                ],
            )
        })
        .collect();
    Ok(Page {
        items,
        next: output
            .is_truncated()
            .then(|| output.marker().map(ToOwned::to_owned))
            .flatten(),
    })
}

fn policy_item(name: &str, arn: Option<&str>) -> Item {
    match arn {
        Some(arn) => {
            let aws = arn.starts_with(AWS_MANAGED);
            Item::new(
                arn,
                name,
                vec![
                    Cell::text(name),
                    if aws {
                        Cell::muted("AWS managed")
                    } else {
                        Cell::text("managed")
                    },
                    Cell::muted(arn),
                ],
            )
            .state("managed")
        }
        None => Item::new(
            name,
            name,
            vec![
                Cell::text(name),
                Cell::text("inline").tone(Tone::Accent),
                Cell::empty(),
            ],
        )
        .state("inline"),
    }
}

/// The managed policies attached to a user or role, then its inline ones.
pub async fn attached(client: &Client, scope: &Scope, errors: &Errors) -> Result<Page> {
    let mut items = Vec::new();
    match scope {
        Scope::IamUser(user) => {
            let managed = client
                .list_attached_user_policies()
                .user_name(user)
                .max_items(1000)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            items.extend(managed.attached_policies().iter().map(|policy| {
                policy_item(
                    policy.policy_name().unwrap_or_default(),
                    policy.policy_arn(),
                )
            }));
            let inline = client
                .list_user_policies()
                .user_name(user)
                .max_items(1000)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            items.extend(
                inline
                    .policy_names()
                    .iter()
                    .map(|name| policy_item(name, None)),
            );
        }
        Scope::IamRole(role) => {
            let managed = client
                .list_attached_role_policies()
                .role_name(role)
                .max_items(1000)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            items.extend(managed.attached_policies().iter().map(|policy| {
                policy_item(
                    policy.policy_name().unwrap_or_default(),
                    policy.policy_arn(),
                )
            }));
            let inline = client
                .list_role_policies()
                .role_name(role)
                .max_items(1000)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            items.extend(
                inline
                    .policy_names()
                    .iter()
                    .map(|name| policy_item(name, None)),
            );
        }
        _ => {
            return Err(BackendError::Other(
                "policies are attached to a user or role".into(),
            ));
        }
    }
    Ok(Page { items, next: None })
}

pub async fn access_keys(client: &Client, scope: &Scope, errors: &Errors) -> Result<Page> {
    let Scope::IamUser(user) = scope else {
        return Err(BackendError::Other("access keys belong to a user".into()));
    };
    let output = client
        .list_access_keys()
        .user_name(user)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut items = Vec::new();
    for key in output.access_key_metadata() {
        let id = key.access_key_id().unwrap_or_default();
        let used = client
            .get_access_key_last_used()
            .access_key_id(id)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        let last = used.access_key_last_used();
        let status = key.status().map(|s| s.as_str()).unwrap_or_default();
        items.push(
            Item::new(
                id,
                id,
                vec![
                    Cell::text(id),
                    Cell::text(status).tone(if status == "Active" {
                        Tone::Good
                    } else {
                        Tone::Muted
                    }),
                    Cell::time(key.create_date().map(timestamp)),
                    Cell::time(last.and_then(|last| last.last_used_date()).map(timestamp)),
                    Cell::muted(
                        last.map(|last| last.service_name())
                            .filter(|service| *service != "N/A")
                            .unwrap_or_default(),
                    ),
                ],
            )
            .state(status),
        );
    }
    Ok(Page { items, next: None })
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match kind {
        Kind::IamUsers => {
            let output = client
                .get_user()
                .user_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let user = output
                .user()
                .ok_or_else(|| BackendError::Other(format!("user {} not found", item.id)))?;
            let groups = client
                .list_groups_for_user()
                .user_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let groups: Vec<&str> = groups.groups().iter().map(|g| g.group_name()).collect();
            Ok(Details {
                sections: vec![
                    Section::new("User")
                        .field("Name", user.user_name())
                        .field("ID", user.user_id())
                        .field("ARN", user.arn())
                        .field("Path", user.path())
                        .field("Groups", groups.join(", "))
                        .field("Created", when(Some(user.create_date())))
                        .field("Password last used", when(user.password_last_used()))
                        .field_opt(
                            "Permissions boundary",
                            user.permissions_boundary()
                                .and_then(|b| b.permissions_boundary_arn()),
                        ),
                    tags_section(user.tags().iter().map(|t| (Some(t.key()), Some(t.value())))),
                ],
            })
        }
        Kind::IamRoles => {
            let output = client
                .get_role()
                .role_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let role = output
                .role()
                .ok_or_else(|| BackendError::Other(format!("role {} not found", item.id)))?;
            let last = role.role_last_used();
            Ok(Details {
                sections: vec![
                    Section::new("Role")
                        .field("Name", role.role_name())
                        .field("ID", role.role_id())
                        .field("ARN", role.arn())
                        .field("Path", role.path())
                        .field_opt("Description", role.description())
                        .field(
                            "Max session",
                            format!("{} h", role.max_session_duration().unwrap_or(3600) / 3600),
                        )
                        .field("Created", when(Some(role.create_date())))
                        .field("Last used", when(last.and_then(|l| l.last_used_date())))
                        .field_opt("Last used in", last.and_then(|l| l.region()))
                        .field_opt(
                            "Permissions boundary",
                            role.permissions_boundary()
                                .and_then(|b| b.permissions_boundary_arn()),
                        ),
                    Section::new("Trust policy").field(
                        "Document",
                        role.assume_role_policy_document()
                            .map(|document| pretty_json(&url_decode(document)))
                            .unwrap_or_default(),
                    ),
                    tags_section(role.tags().iter().map(|t| (Some(t.key()), Some(t.value())))),
                ],
            })
        }
        Kind::IamPolicies | Kind::IamAttachedPolicies
            if item.state.as_deref() != Some("inline") =>
        {
            let output = client
                .get_policy()
                .policy_arn(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let policy = output
                .policy()
                .ok_or_else(|| BackendError::Other(format!("policy {} not found", item.id)))?;
            Ok(Details {
                sections: vec![
                    Section::new("Policy")
                        .field_opt("Name", policy.policy_name())
                        .field_opt("ARN", policy.arn())
                        .field_opt("ID", policy.policy_id())
                        .field_opt("Path", policy.path())
                        .field_opt("Description", policy.description())
                        .field_opt("Default version", policy.default_version_id())
                        .field(
                            "Attached to",
                            policy.attachment_count().unwrap_or_default().to_string(),
                        )
                        .field(
                            "Boundary of",
                            policy
                                .permissions_boundary_usage_count()
                                .unwrap_or_default()
                                .to_string(),
                        )
                        .field("Created", when(policy.create_date()))
                        .field("Updated", when(policy.update_date())),
                    Section::new("Document")
                        .field("Statement", document(client, scope, item, errors).await?),
                ],
            })
        }
        Kind::IamAttachedPolicies => Ok(Details {
            sections: vec![
                Section::new("Inline policy").field("Name", &item.id).field(
                    "Of",
                    match scope {
                        Scope::IamUser(user) => format!("user {user}"),
                        Scope::IamRole(role) => format!("role {role}"),
                        _ => String::new(),
                    },
                ),
                Section::new("Document")
                    .field("Statement", document(client, scope, item, errors).await?),
            ],
        }),
        Kind::IamAccessKeys => {
            let output = client
                .get_access_key_last_used()
                .access_key_id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let last = output.access_key_last_used();
            Ok(Details {
                sections: vec![
                    Section::new("Access key")
                        .field("ID", &item.id)
                        .field_opt("User", output.user_name())
                        .field_opt("Status", item.state.clone())
                        .field("Created", item.cells[2].text.clone())
                        .field("Last used", when(last.and_then(|l| l.last_used_date())))
                        .field_opt("Service", last.map(|l| l.service_name()))
                        .field_opt("Region", last.map(|l| l.region())),
                ],
            })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no IAM kind"))),
    }
}

/// The policy document, pretty JSON: the default version of a managed policy, or an inline one.
async fn document(client: &Client, scope: &Scope, item: &Item, errors: &Errors) -> Result<String> {
    let text = if item.state.as_deref() == Some("inline") {
        match scope {
            Scope::IamUser(user) => client
                .get_user_policy()
                .user_name(user)
                .policy_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?
                .policy_document()
                .to_owned(),
            Scope::IamRole(role) => client
                .get_role_policy()
                .role_name(role)
                .policy_name(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?
                .policy_document()
                .to_owned(),
            _ => {
                return Err(BackendError::Other(
                    "an inline policy needs its user or role".into(),
                ));
            }
        }
    } else {
        let policy = client
            .get_policy()
            .policy_arn(&item.id)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        let version = policy
            .policy()
            .and_then(|policy| policy.default_version_id())
            .ok_or_else(|| BackendError::Other(format!("{} has no default version", item.name)))?;
        client
            .get_policy_version()
            .policy_arn(&item.id)
            .version_id(version)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?
            .policy_version()
            .and_then(|version| version.document())
            .unwrap_or_default()
            .to_owned()
    };
    Ok(pretty_json(&url_decode(&text)))
}

/// The user or role an action on `item` is about.
fn principal<'a>(kind: Kind, scope: &'a Scope, item: &'a Item) -> Result<(&'static str, &'a str)> {
    match (kind, scope) {
        (Kind::IamUsers, _) => Ok(("user", &item.id)),
        (Kind::IamRoles, _) => Ok(("role", &item.id)),
        (_, Scope::IamUser(user)) => Ok(("user", user)),
        (_, Scope::IamRole(role)) => Ok(("role", role)),
        _ => Err(BackendError::Other("this needs a user or role".into())),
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
    match action {
        Action::ShowDocument => {
            let text = document(client, scope, item, errors).await?;
            Ok(Outcome {
                message: format!("Document of {}", item.name),
                output: Some((format!("Policy · {}", item.name), text)),
                ..Outcome::default()
            })
        }
        Action::AttachPolicy => {
            let arn = input(inputs, 0, "Policy ARN")?;
            let (what, name) = principal(kind, scope, item)?;
            if what == "user" {
                client
                    .attach_user_policy()
                    .user_name(name)
                    .policy_arn(arn)
                    .send()
                    .await
                    .map_err(|error| errors.sdk(error))?;
            } else {
                client
                    .attach_role_policy()
                    .role_name(name)
                    .policy_arn(arn)
                    .send()
                    .await
                    .map_err(|error| errors.sdk(error))?;
            }
            Ok(Outcome::message(format!("{arn} attached to {what} {name}")))
        }
        Action::DetachPolicy => {
            let (what, name) = principal(kind, scope, item)?;
            if what == "user" {
                client
                    .detach_user_policy()
                    .user_name(name)
                    .policy_arn(&item.id)
                    .send()
                    .await
                    .map_err(|error| errors.sdk(error))?;
            } else {
                client
                    .detach_role_policy()
                    .role_name(name)
                    .policy_arn(&item.id)
                    .send()
                    .await
                    .map_err(|error| errors.sdk(error))?;
            }
            Ok(Outcome::message(format!(
                "{} detached from {what} {name}",
                item.name
            )))
        }
        Action::ActivateKey | Action::DeactivateKey => {
            let Scope::IamUser(user) = scope else {
                return Err(BackendError::Other("access keys belong to a user".into()));
            };
            let (status, done) = if action == Action::ActivateKey {
                (StatusType::Active, "activated")
            } else {
                (StatusType::Inactive, "deactivated")
            };
            client
                .update_access_key()
                .user_name(user)
                .access_key_id(&item.id)
                .status(status)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Access key {} {done}", item.id)))
        }
        Action::DeleteKey => {
            let Scope::IamUser(user) = scope else {
                return Err(BackendError::Other("access keys belong to a user".into()));
            };
            client
                .delete_access_key()
                .user_name(user)
                .access_key_id(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Access key {} deleted", item.id)))
        }
        _ => Err(BackendError::Other(format!(
            "{action:?} is not possible for {kind:?}"
        ))),
    }
}
