//! ECS: clusters, services and tasks; deployments, desired counts, logs and ECS Exec.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use aws_sdk_ecs::{
    Client,
    types::{ClusterField, Task},
};

use super::{input, tags_section, timestamp, when};
use crate::{
    backend::BackendError,
    errors::Errors,
    model::{LogSource, Outcome, Shell},
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// A container of a task definition and where its logs go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    /// The `awslogs` log group and stream prefix, if it logs to CloudWatch.
    pub group: Option<String>,
    pub prefix: Option<String>,
}

/// The containers of task definitions. A revision never changes, so they are read once.
#[derive(Debug, Default)]
pub struct TaskDefinitions(Mutex<HashMap<String, Vec<Container>>>);

impl TaskDefinitions {
    async fn containers(
        &self,
        client: &Client,
        arn: &str,
        errors: &Errors,
    ) -> Result<Vec<Container>> {
        if let Some(containers) = self.lock().get(arn) {
            return Ok(containers.clone());
        }
        let output = client
            .describe_task_definition()
            .task_definition(arn)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        let containers: Vec<Container> = output
            .task_definition()
            .map(|definition| definition.container_definitions())
            .unwrap_or_default()
            .iter()
            .map(|container| {
                let options = container
                    .log_configuration()
                    .filter(|config| config.log_driver().as_str() == "awslogs")
                    .and_then(|config| config.options());
                let option = |key: &str| options.and_then(|options| options.get(key)).cloned();
                Container {
                    name: container.name().unwrap_or_default().to_owned(),
                    group: option("awslogs-group"),
                    prefix: option("awslogs-stream-prefix"),
                }
            })
            .collect();
        self.lock().insert(arn.to_owned(), containers.clone());
        Ok(containers)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<Container>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `arn:aws:ecs:…:task-definition/shop-api:42` → `shop-api:42`
fn short(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

pub async fn clusters(client: &Client, token: Option<String>, errors: &Errors) -> Result<Page> {
    let output = client
        .list_clusters()
        .max_results(100)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    if output.cluster_arns().is_empty() {
        return Ok(Page::default());
    }
    let described = client
        .describe_clusters()
        .set_clusters(Some(output.cluster_arns().to_vec()))
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let items = described
        .clusters()
        .iter()
        .map(|cluster| {
            let arn = cluster.cluster_arn().unwrap_or_default();
            let name = cluster.cluster_name().unwrap_or_default();
            let status = cluster.status().unwrap_or_default();
            let count = |n: i32| Cell::number(n.to_string(), n.into());
            Item::new(
                arn,
                name,
                vec![
                    Cell::text(name),
                    Cell::text(status).tone(if status == "ACTIVE" {
                        Tone::Good
                    } else {
                        Tone::Warn
                    }),
                    count(cluster.active_services_count()),
                    count(cluster.running_tasks_count()),
                    count(cluster.pending_tasks_count()),
                    count(cluster.registered_container_instances_count()),
                ],
            )
            .opens(Kind::EcsServices, Scope::Cluster(arn.to_owned()))
        })
        .collect();
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

pub async fn services(
    client: &Client,
    definitions: &TaskDefinitions,
    scope: &Scope,
    token: Option<String>,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Cluster(cluster) = scope else {
        return Err(BackendError::Other("services belong to a cluster".into()));
    };
    let output = client
        .list_services()
        .cluster(cluster)
        .max_results(100)
        .set_next_token(token)
        .send()
        .await
        .map_err(|error| errors.sdk(error))?;
    let mut items = Vec::new();
    // DescribeServices takes at most ten
    for arns in output.service_arns().chunks(10) {
        let described = client
            .describe_services()
            .cluster(cluster)
            .set_services(Some(arns.to_vec()))
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        for service in described.services() {
            let name = service.service_name().unwrap_or_default();
            let status = service.status().unwrap_or_default();
            let (desired, running) = (service.desired_count(), service.running_count());
            let rollout = service
                .deployments()
                .iter()
                .find(|deployment| deployment.status() == Some("PRIMARY"))
                .and_then(|deployment| deployment.rollout_state())
                .map(|state| state.as_str().replace('_', " ").to_lowercase())
                .unwrap_or_default();
            let launch = service
                .launch_type()
                .map(|launch| launch.as_str().to_owned())
                .or_else(|| {
                    service
                        .capacity_provider_strategy()
                        .first()
                        .map(|strategy| strategy.capacity_provider().to_owned())
                })
                .unwrap_or_default();
            let definition = service.task_definition().unwrap_or_default();
            let mut item = Item::new(
                name,
                name,
                vec![
                    Cell::text(name),
                    Cell::text(status).tone(if status == "ACTIVE" {
                        Tone::Normal
                    } else {
                        Tone::Warn
                    }),
                    Cell::number(format!("{running}/{desired}"), running.into()).tone(
                        if running < desired {
                            Tone::Warn
                        } else {
                            Tone::Good
                        },
                    ),
                    Cell::text(&rollout).tone(match rollout.as_str() {
                        "completed" => Tone::Good,
                        "failed" => Tone::Bad,
                        _ => Tone::Accent,
                    }),
                    Cell::muted(launch),
                    Cell::muted(short(definition)),
                ],
            )
            // the default of the desired count
            .state(desired.to_string())
            .opens(
                Kind::EcsTasks,
                Scope::Service {
                    cluster: cluster.clone(),
                    service: name.to_owned(),
                },
            );
            if !definition.is_empty()
                && let Some(group) = definitions
                    .containers(client, definition, errors)
                    .await?
                    .into_iter()
                    .find_map(|container| container.group)
            {
                item = item.logs(LogSource::CloudWatch {
                    group,
                    stream: None,
                });
            }
            items.push(item);
        }
    }
    Ok(Page {
        items,
        next: output.next_token().map(ToOwned::to_owned),
    })
}

/// The running tasks of a service, then the stopped ones ECS still knows (about an hour).
pub async fn tasks(
    client: &Client,
    definitions: &TaskDefinitions,
    scope: &Scope,
    errors: &Errors,
) -> Result<Page> {
    let Scope::Service { cluster, service } = scope else {
        return Err(BackendError::Other("tasks belong to a service".into()));
    };
    let mut items = Vec::new();
    for desired in [
        aws_sdk_ecs::types::DesiredStatus::Running,
        aws_sdk_ecs::types::DesiredStatus::Stopped,
    ] {
        let output = client
            .list_tasks()
            .cluster(cluster)
            .service_name(service)
            .desired_status(desired)
            .max_results(100)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        if output.task_arns().is_empty() {
            continue;
        }
        let described = client
            .describe_tasks()
            .cluster(cluster)
            .set_tasks(Some(output.task_arns().to_vec()))
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        let mut tasks: Vec<&Task> = described.tasks().iter().collect();
        tasks.sort_by_key(|task| std::cmp::Reverse(task.started_at().map(timestamp)));
        for task in tasks {
            items.push(task_item(client, definitions, cluster, task, errors).await?);
        }
    }
    Ok(Page { items, next: None })
}

async fn task_item(
    client: &Client,
    definitions: &TaskDefinitions,
    cluster: &str,
    task: &Task,
    errors: &Errors,
) -> Result<Item> {
    let arn = task.task_arn().unwrap_or_default();
    let id = short(arn);
    let status = task.last_status().unwrap_or_default();
    let health = task
        .health_status()
        .map(|health| health.as_str().to_lowercase())
        .unwrap_or_default();
    let definition = task.task_definition_arn().unwrap_or_default();
    let containers = if definition.is_empty() {
        Vec::new()
    } else {
        definitions.containers(client, definition, errors).await?
    };
    // the container that runs the Exec agent, else the first one
    let exec = task
        .containers()
        .iter()
        .find(|container| {
            container.managed_agents().iter().any(|agent| {
                agent
                    .name()
                    .is_some_and(|name| name.as_str() == "ExecuteCommandAgent")
                    && agent.last_status() == Some("RUNNING")
            })
        })
        .or_else(|| task.containers().first())
        .and_then(|container| container.name());
    let mut item = Item::new(
        arn,
        id,
        vec![
            Cell::text(id),
            Cell::text(status).tone(match status {
                "RUNNING" => Tone::Good,
                "STOPPED" | "DELETED" => Tone::Muted,
                _ => Tone::Accent,
            }),
            Cell::text(&health).tone(match health.as_str() {
                "healthy" => Tone::Good,
                "unhealthy" => Tone::Bad,
                _ => Tone::Muted,
            }),
            Cell::muted(short(definition)),
            Cell::time(task.started_at().map(timestamp)),
            Cell::text(task.stopped_reason().unwrap_or_default()).tone(Tone::Warn),
        ],
    )
    .state(status);
    // the logs of the exec container, else the first one that logs to CloudWatch
    if let Some(container) = containers
        .iter()
        .filter(|container| container.group.is_some())
        .find(|container| Some(container.name.as_str()) == exec)
        .or_else(|| {
            containers
                .iter()
                .find(|container| container.group.is_some())
        })
    {
        item = item.logs(LogSource::CloudWatch {
            group: container.group.clone().unwrap_or_default(),
            stream: container
                .prefix
                .as_ref()
                .map(|prefix| format!("{prefix}/{}/{id}", container.name)),
        });
    }
    if task.enable_execute_command()
        && let Some(container) = exec
    {
        item = item.shell(Shell::Task {
            cluster: cluster.to_owned(),
            task: arn.to_owned(),
            container: container.to_owned(),
        });
    }
    Ok(item)
}

pub async fn describe(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    item: &Item,
    errors: &Errors,
) -> Result<Details> {
    match (kind, scope) {
        (Kind::EcsClusters, _) => {
            let output = client
                .describe_clusters()
                .clusters(&item.id)
                .include(ClusterField::Settings)
                .include(ClusterField::Tags)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let cluster = output
                .clusters()
                .first()
                .ok_or_else(|| BackendError::Other(format!("cluster {} not found", item.name)))?;
            let providers = cluster.capacity_providers().join(", ");
            let insights = cluster
                .settings()
                .iter()
                .find(|setting| {
                    setting
                        .name()
                        .is_some_and(|n| n.as_str() == "containerInsights")
                })
                .and_then(|setting| setting.value())
                .unwrap_or_default();
            Ok(Details {
                sections: vec![
                    Section::new("Cluster")
                        .field_opt("Name", cluster.cluster_name())
                        .field_opt("Status", cluster.status())
                        .field("Services", cluster.active_services_count().to_string())
                        .field("Running tasks", cluster.running_tasks_count().to_string())
                        .field("Pending tasks", cluster.pending_tasks_count().to_string())
                        .field(
                            "Container instances",
                            cluster.registered_container_instances_count().to_string(),
                        )
                        .field("Capacity providers", providers)
                        .field("Container Insights", insights)
                        .field_opt("ARN", cluster.cluster_arn()),
                    tags_section(cluster.tags().iter().map(|t| (t.key(), t.value()))),
                ],
            })
        }
        (Kind::EcsServices, Scope::Cluster(cluster)) => {
            let output = client
                .describe_services()
                .cluster(cluster)
                .services(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let service = output
                .services()
                .first()
                .ok_or_else(|| BackendError::Other(format!("service {} not found", item.name)))?;
            let network = service
                .network_configuration()
                .and_then(|network| network.awsvpc_configuration());
            let mut deployments = Section::new("Deployments");
            deployments.fields = service
                .deployments()
                .iter()
                .map(|deployment| {
                    (
                        deployment.status().unwrap_or_default().to_lowercase(),
                        format!(
                            "{} · {}/{} running · {} · {}",
                            short(deployment.task_definition().unwrap_or_default()),
                            deployment.running_count(),
                            deployment.desired_count(),
                            deployment
                                .rollout_state()
                                .map(|state| state.as_str().to_lowercase())
                                .unwrap_or_default(),
                            when(deployment.created_at()),
                        ),
                    )
                })
                .collect();
            let mut events = Section::new("Events");
            events.fields = service
                .events()
                .iter()
                .take(12)
                .map(|event| {
                    (
                        when(event.created_at()),
                        event.message().unwrap_or_default().to_owned(),
                    )
                })
                .collect();
            Ok(Details {
                sections: vec![
                    Section::new("Service")
                        .field_opt("Name", service.service_name())
                        .field_opt("Status", service.status())
                        .field("Desired", service.desired_count().to_string())
                        .field("Running", service.running_count().to_string())
                        .field("Pending", service.pending_count().to_string())
                        .field_opt(
                            "Launch type",
                            service.launch_type().map(|l| l.as_str().to_owned()),
                        )
                        .field_opt("Platform", service.platform_version())
                        .field_opt("Task definition", service.task_definition().map(short))
                        .field(
                            "ECS Exec",
                            if service.enable_execute_command() {
                                "on"
                            } else {
                                "off"
                            },
                        )
                        .field("Created", when(service.created_at()))
                        .field_opt("ARN", service.service_arn()),
                    Section::new("Network")
                        .field(
                            "Subnets",
                            network.map(|n| n.subnets().join(", ")).unwrap_or_default(),
                        )
                        .field(
                            "Security groups",
                            network
                                .map(|n| n.security_groups().join(", "))
                                .unwrap_or_default(),
                        )
                        .field(
                            "Load balancers",
                            service
                                .load_balancers()
                                .iter()
                                .filter_map(|lb| lb.target_group_arn().map(short))
                                .collect::<Vec<_>>()
                                .join(", "),
                        ),
                    deployments,
                    events,
                ],
            })
        }
        (Kind::EcsTasks, Scope::Service { cluster, .. }) => {
            let output = client
                .describe_tasks()
                .cluster(cluster)
                .tasks(&item.id)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            let task = output
                .tasks()
                .first()
                .ok_or_else(|| BackendError::Other(format!("task {} not found", item.name)))?;
            let mut containers = Section::new("Containers");
            containers.fields = task
                .containers()
                .iter()
                .map(|container| {
                    let mut text = container.last_status().unwrap_or_default().to_lowercase();
                    if let Some(health) = container.health_status() {
                        text.push_str(&format!(", {}", health.as_str().to_lowercase()));
                    }
                    if let Some(code) = container.exit_code() {
                        text.push_str(&format!(", exit code {code}"));
                    }
                    if let Some(reason) = container.reason() {
                        text.push_str(&format!(" · {reason}"));
                    }
                    if let Some(image) = container.image() {
                        text.push_str(&format!(" · {image}"));
                    }
                    (container.name().unwrap_or_default().to_owned(), text)
                })
                .collect();
            Ok(Details {
                sections: vec![
                    Section::new("Task")
                        .field("ID", &item.name)
                        .field_opt("Status", task.last_status())
                        .field_opt("Desired", task.desired_status())
                        .field_opt(
                            "Health",
                            task.health_status().map(|h| h.as_str().to_lowercase()),
                        )
                        .field_opt("Task definition", task.task_definition_arn().map(short))
                        .field_opt("Group", task.group())
                        .field_opt(
                            "Launch type",
                            task.launch_type().map(|l| l.as_str().to_owned()),
                        )
                        .field_opt("CPU", task.cpu())
                        .field_opt("Memory", task.memory())
                        .field_opt("Zone", task.availability_zone())
                        .field(
                            "ECS Exec",
                            if task.enable_execute_command() {
                                "on"
                            } else {
                                "off"
                            },
                        )
                        .field("Started", when(task.started_at()))
                        .field("Stopped", when(task.stopped_at()))
                        .field_opt("Stopped because", task.stopped_reason())
                        .field_opt("ARN", task.task_arn()),
                    containers,
                ],
            })
        }
        _ => Err(BackendError::Other(format!("{kind:?} is no ECS kind"))),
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
    match (kind, scope, action) {
        (Kind::EcsServices, Scope::Cluster(cluster), Action::ForceDeployment) => {
            client
                .update_service()
                .cluster(cluster)
                .service(&item.id)
                .force_new_deployment(true)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "New deployment of {} started",
                item.name
            )))
        }
        (Kind::EcsServices, Scope::Cluster(cluster), Action::SetDesiredCount) => {
            let text = input(inputs, 0, "Desired count")?;
            let count: i32 = text
                .parse()
                .ok()
                .filter(|count| *count >= 0)
                .ok_or_else(|| BackendError::Other(format!("{text:?} is no count")))?;
            client
                .update_service()
                .cluster(cluster)
                .service(&item.id)
                .desired_count(count)
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!(
                "{} now wants {count} tasks",
                item.name
            )))
        }
        (Kind::EcsTasks, Scope::Service { cluster, .. }, Action::StopTask) => {
            client
                .stop_task()
                .cluster(cluster)
                .task(&item.id)
                .reason("Stopped with cloudeck")
                .send()
                .await
                .map_err(|error| errors.sdk(error))?;
            Ok(Outcome::message(format!("Stopping task {}", item.name)))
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
    fn short_names_of_arns() {
        assert_eq!(
            short("arn:aws:ecs:eu-central-1:111122223333:task-definition/shop-api:42"),
            "shop-api:42"
        );
        assert_eq!(short("shop-api:42"), "shop-api:42");
    }
}
