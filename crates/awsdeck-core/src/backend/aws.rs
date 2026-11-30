use std::{
    collections::HashMap,
    env,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use aws_config::{BehaviorVersion, Region, SdkConfig, profile::ProfileFileCredentialsProvider};
use aws_sdk_ssm::{
    operation::get_command_invocation::GetCommandInvocationError, types::CommandInvocationStatus,
};
use jiff::{SignedDuration, Timestamp};

use super::{Backend, BackendError, Handover, Identity, Tail};
use crate::{
    catalog,
    errors::Errors,
    host,
    model::{LogLine, LogSource, Outcome, Target},
    profiles::{self, Profile, ProfileKind},
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Section, Tone},
    services::{ec2, ecr, lambda, logs, s3, ssm},
};

/// How long a script on an instance may take before awsdeck gives up waiting.
const COMMAND_WAIT: Duration = Duration::from_secs(50);
const COMMAND_POLL: Duration = Duration::from_millis(700);

/// Talks to AWS with the credentials of the user's profiles.
#[derive(Debug, Default)]
pub struct AwsBackend {
    /// One SDK config per profile and region; it caches the credentials.
    configs: Mutex<HashMap<(String, String), SdkConfig>>,
}

impl AwsBackend {
    pub fn new() -> Self {
        Self::default()
    }

    async fn config(&self, target: &Target) -> SdkConfig {
        let key = (target.profile.clone(), target.region.clone());
        if let Some(config) = self.lock().get(&key) {
            return config.clone();
        }
        let config = aws_config::defaults(BehaviorVersion::latest())
            .profile_name(&target.profile)
            // explicitly from the profile: the default chain would prefer AWS_ACCESS_KEY_ID & co. over every profile
            .credentials_provider(
                ProfileFileCredentialsProvider::builder()
                    .profile_name(&target.profile)
                    .build(),
            )
            .region(Region::new(target.region.clone()))
            .load()
            .await;
        self.lock().insert(key, config.clone());
        config
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), SdkConfig>> {
        self.configs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kind(profile: &str) -> Option<ProfileKind> {
        profiles::load()
            .into_iter()
            .find(|p| p.name == profile)
            .map(|p| p.kind)
    }

    fn errors(profile: &str) -> Errors {
        Errors {
            sso: Self::kind(profile) == Some(ProfileKind::Sso),
        }
    }

    /// The target for `scope`: S3 buckets have their own region.
    fn scoped(target: &Target, scope: &Scope) -> Target {
        target.in_region(catalog::region_of(scope, &target.region))
    }

    async fn ec2(&self, target: &Target) -> aws_sdk_ec2::Client {
        aws_sdk_ec2::Client::new(&self.config(target).await)
    }

    async fn s3(&self, target: &Target) -> aws_sdk_s3::Client {
        aws_sdk_s3::Client::new(&self.config(target).await)
    }

    async fn lambda(&self, target: &Target) -> aws_sdk_lambda::Client {
        aws_sdk_lambda::Client::new(&self.config(target).await)
    }

    async fn cloudwatch_logs(&self, target: &Target) -> aws_sdk_cloudwatchlogs::Client {
        aws_sdk_cloudwatchlogs::Client::new(&self.config(target).await)
    }

    async fn ecr(&self, target: &Target) -> aws_sdk_ecr::Client {
        aws_sdk_ecr::Client::new(&self.config(target).await)
    }

    async fn ssm(&self, target: &Target) -> aws_sdk_ssm::Client {
        aws_sdk_ssm::Client::new(&self.config(target).await)
    }

    /// Runs `script` on the instance with `AWS-RunShellScript` and waits for its output.
    async fn run_script(
        &self,
        target: &Target,
        instance_id: &str,
        script: &str,
        comment: &str,
    ) -> Result<String, BackendError> {
        let errors = Self::errors(&target.profile);
        let ssm = aws_sdk_ssm::Client::new(&self.config(target).await);
        let sent = ssm
            .send_command()
            .document_name("AWS-RunShellScript")
            .instance_ids(instance_id)
            .parameters("commands", vec![script.to_owned()])
            .parameters("executionTimeout", vec![COMMAND_WAIT.as_secs().to_string()])
            .comment(comment)
            .timeout_seconds(60)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        let command_id = sent
            .command()
            .and_then(|command| command.command_id())
            .ok_or_else(|| BackendError::Other("SSM returned no command ID".into()))?;

        let deadline = Instant::now() + COMMAND_WAIT;
        loop {
            tokio::time::sleep(COMMAND_POLL).await;
            let output = match ssm
                .get_command_invocation()
                .command_id(command_id)
                .instance_id(instance_id)
                .send()
                .await
            {
                Ok(output) => output,
                // right after sending, SSM may not know the invocation yet
                Err(error)
                    if matches!(
                        error.as_service_error(),
                        Some(GetCommandInvocationError::InvocationDoesNotExist(_))
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(errors.sdk(error)),
            };
            match output.status() {
                Some(CommandInvocationStatus::Success) => {
                    return Ok(output
                        .standard_output_content()
                        .unwrap_or_default()
                        .to_owned());
                }
                Some(
                    CommandInvocationStatus::Pending
                    | CommandInvocationStatus::InProgress
                    | CommandInvocationStatus::Delayed,
                )
                | None => {}
                Some(status) => {
                    let errors = output.standard_error_content().unwrap_or_default();
                    let tail: Vec<&str> = errors.lines().rev().take(3).collect();
                    return Err(BackendError::Other(format!(
                        "command on the instance: {}: {}",
                        status.as_str(),
                        tail.join(" / ")
                    )));
                }
            }
            if Instant::now() > deadline {
                return Err(BackendError::Other(format!(
                    "the instance did not answer within {} s",
                    COMMAND_WAIT.as_secs()
                )));
            }
        }
    }

    async fn containers(&self, target: &Target, scope: &Scope) -> Result<Page, BackendError> {
        let Scope::Instance(instance) = scope else {
            return Err(BackendError::Other(
                "containers belong to an instance".into(),
            ));
        };
        let output = self
            .run_script(
                target,
                instance,
                host::CONTAINERS_SCRIPT,
                "awsdeck: containers",
            )
            .await?;
        let containers = host::parse_containers(&output).map_err(BackendError::Other)?;
        Ok(Page {
            items: containers.into_iter().map(container_item).collect(),
            next: None,
        })
    }
}

pub(crate) fn container_item(container: host::Container) -> Item {
    let tone = if !container.is_ok() {
        Tone::Bad
    } else if container.health.as_deref() == Some("healthy") {
        Tone::Good
    } else {
        Tone::Normal
    };
    let mut item = Item::new(
        &container.name,
        &container.name,
        vec![
            Cell::text(&container.name),
            Cell::text(&container.status).tone(tone),
            Cell::muted(container.cpu.clone().unwrap_or_default()),
            Cell::muted(container.memory.clone().unwrap_or_default()),
            Cell::muted(&container.image),
        ],
    )
    .state(container.state.clone());
    item.raw = Some(container.raw);
    item
}

/// Whether `program` is in a folder of `PATH`.
fn on_path(program: &str) -> bool {
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[async_trait]
impl Backend for AwsBackend {
    fn profiles(&self) -> Vec<Profile> {
        profiles::load()
    }

    async fn identity(&self, profile: &str, region: &str) -> Result<Identity, BackendError> {
        let target = Target {
            profile: profile.to_owned(),
            region: region.to_owned(),
        };
        let output = aws_sdk_sts::Client::new(&self.config(&target).await)
            .get_caller_identity()
            .send()
            .await
            .map_err(|error| Self::errors(profile).sdk(error))?;
        Ok(Identity {
            account: output.account().unwrap_or_default().to_owned(),
            arn: output.arn().unwrap_or_default().to_owned(),
        })
    }

    fn login(&self, profile: &str) -> Handover {
        match Self::kind(profile) {
            Some(ProfileKind::Sso) => Handover::Run {
                program: "aws".into(),
                args: ["sso", "login", "--profile", profile]
                    .map(Into::into)
                    .into(),
            },
            Some(kind) => Handover::Unsupported(format!(
                "profile {profile} uses {}, there is nothing to log in to",
                kind.label()
            )),
            None => {
                Handover::Unsupported(format!("there is no profile {profile} in ~/.aws/config"))
            }
        }
    }

    fn forget_credentials(&self, profile: &str) {
        self.lock().retain(|(name, _), _| name != profile);
    }

    async fn list(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        token: Option<String>,
    ) -> Result<Page, BackendError> {
        let target = Self::scoped(target, scope);
        let errors = Self::errors(&target.profile);
        match kind {
            Kind::Ec2Containers => self.containers(&target, scope).await,
            Kind::Ec2Instances
            | Kind::Ec2Volumes
            | Kind::Ec2Addresses
            | Kind::Ec2SecurityGroups
            | Kind::Ec2SecurityGroupRules => {
                ec2::list(&self.ec2(&target).await, kind, scope, token, &errors).await
            }
            Kind::S3Buckets => s3::buckets(&self.s3(&target).await, token, &errors).await,
            Kind::S3Objects => s3::objects(&self.s3(&target).await, scope, token, &errors).await,
            Kind::S3Versions => s3::versions(&self.s3(&target).await, scope, token, &errors).await,
            Kind::LambdaFunctions => {
                lambda::functions(&self.lambda(&target).await, token, &errors).await
            }
            Kind::LambdaVersions => {
                lambda::versions(&self.lambda(&target).await, scope, token, &errors).await
            }
            Kind::LogGroups => {
                logs::groups(&self.cloudwatch_logs(&target).await, token, &errors).await
            }
            Kind::LogStreams => {
                logs::streams(&self.cloudwatch_logs(&target).await, scope, token, &errors).await
            }
            Kind::EcrRepositories => {
                ecr::repositories(&self.ecr(&target).await, token, &errors).await
            }
            Kind::EcrImages => ecr::images(&self.ecr(&target).await, scope, token, &errors).await,
            Kind::SsmParameters => ssm::parameters(&self.ssm(&target).await, token, &errors).await,
            Kind::SsmDocuments => ssm::documents(&self.ssm(&target).await, token, &errors).await,
            Kind::SsmCommands => ssm::commands(&self.ssm(&target).await, &errors).await,
        }
    }

    async fn describe(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        item: &Item,
    ) -> Result<Details, BackendError> {
        let target = Self::scoped(target, scope);
        let errors = Self::errors(&target.profile);
        match kind {
            Kind::Ec2Containers => Ok(Details {
                sections: vec![Section {
                    title: "Container".into(),
                    fields: catalog::info(kind)
                        .columns
                        .iter()
                        .zip(&item.cells)
                        .map(|(column, cell)| (column.title.to_lowercase(), cell.text.clone()))
                        .filter(|(_, value)| !value.is_empty())
                        .collect(),
                }],
            }),
            Kind::S3Buckets | Kind::S3Objects | Kind::S3Versions => {
                s3::describe(&self.s3(&target).await, kind, scope, item, &errors).await
            }
            Kind::LambdaFunctions | Kind::LambdaVersions => {
                lambda::describe(&self.lambda(&target).await, kind, scope, item, &errors).await
            }
            Kind::LogGroups | Kind::LogStreams => {
                logs::describe(
                    &self.cloudwatch_logs(&target).await,
                    kind,
                    scope,
                    item,
                    &errors,
                )
                .await
            }
            Kind::EcrRepositories | Kind::EcrImages => {
                ecr::describe(&self.ecr(&target).await, kind, scope, item, &errors).await
            }
            Kind::SsmParameters | Kind::SsmDocuments | Kind::SsmCommands => {
                ssm::describe(&self.ssm(&target).await, kind, item, &errors).await
            }
            Kind::Ec2Instances
            | Kind::Ec2Volumes
            | Kind::Ec2Addresses
            | Kind::Ec2SecurityGroups
            | Kind::Ec2SecurityGroupRules => {
                ec2::describe(&self.ec2(&target).await, kind, item, &errors).await
            }
        }
    }

    async fn raw(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        item: &Item,
    ) -> Result<String, BackendError> {
        if let Some(raw) = &item.raw {
            let value: serde_json::Value = serde_json::from_str(raw)
                .map_err(|error| BackendError::Other(error.to_string()))?;
            return serde_json::to_string_pretty(&value)
                .map_err(|error| BackendError::Other(error.to_string()));
        }
        let target = Self::scoped(target, scope);
        let args = catalog::raw_command(kind, scope, item)
            .ok_or_else(|| BackendError::Other("there is no raw JSON for this".into()))?;
        let output = tokio::process::Command::new("aws")
            .args(&args)
            .args([
                "--profile",
                &target.profile,
                "--region",
                &target.region,
                "--output",
                "json",
            ])
            .env("AWS_PAGER", "")
            .output()
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => BackendError::Other(
                    "the raw JSON needs the AWS CLI v2: brew install awscli".into(),
                ),
                _ => BackendError::Other(format!("cannot run aws: {error}")),
            })?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(BackendError::Other(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ))
        }
    }

    async fn act(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        item: &Item,
        action: Action,
        inputs: &[String],
    ) -> Result<Outcome, BackendError> {
        let target = Self::scoped(target, scope);
        let errors = Self::errors(&target.profile);
        match kind {
            Kind::S3Buckets | Kind::S3Objects | Kind::S3Versions => {
                s3::act(
                    &self.s3(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::LambdaFunctions | Kind::LambdaVersions => {
                lambda::act(
                    &self.lambda(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::LogGroups | Kind::LogStreams => {
                logs::act(
                    &self.cloudwatch_logs(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::EcrRepositories | Kind::EcrImages => {
                ecr::act(&self.ecr(&target).await, kind, scope, item, action, &errors).await
            }
            Kind::SsmParameters | Kind::SsmDocuments | Kind::SsmCommands => {
                ssm::act(
                    &self.ssm(&target).await,
                    kind,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::Ec2Instances
            | Kind::Ec2Volumes
            | Kind::Ec2Addresses
            | Kind::Ec2SecurityGroups
            | Kind::Ec2SecurityGroupRules
            | Kind::Ec2Containers => ec2::act(
                &self.ec2(&target).await,
                kind,
                scope,
                item,
                action,
                inputs,
                &errors,
            )
            .await
            .map(Outcome::message),
        }
    }

    async fn logs(
        &self,
        target: &Target,
        source: &LogSource,
        since: Option<Timestamp>,
        start: Timestamp,
        pattern: Option<&str>,
    ) -> Result<Vec<LogLine>, BackendError> {
        match source {
            LogSource::Container {
                instance,
                container,
            } => {
                // the newest line again would be shown twice: start just after it
                let since = since.map(|at| {
                    let after = at + SignedDuration::from_nanos(1);
                    format!("{}.{:09}", after.as_second(), after.subsec_nanosecond())
                });
                let script =
                    host::logs_script(container, since.as_deref()).map_err(BackendError::Other)?;
                let output = self
                    .run_script(target, instance, &script, "awsdeck: logs")
                    .await?;
                Ok(host::parse_logs(&output))
            }
            LogSource::CloudWatch { group, stream } => {
                // CloudWatch has milliseconds: the next one after the newest line
                let start = since.map_or(start, |at| at + SignedDuration::from_millis(1));
                logs::events(
                    &self.cloudwatch_logs(target).await,
                    group,
                    stream.as_deref(),
                    start,
                    pattern,
                    &Self::errors(&target.profile),
                )
                .await
            }
        }
    }

    async fn live_tail(&self, target: &Target, group: &str) -> Result<Tail, BackendError> {
        logs::live_tail(
            &self.cloudwatch_logs(target).await,
            group,
            &Self::errors(&target.profile),
        )
        .await
    }

    fn shell(&self, target: &Target, instance_id: &str, command: Option<&str>) -> Handover {
        if !on_path("session-manager-plugin") {
            return Handover::Unsupported(
                "the Session Manager plugin is missing: brew install --cask session-manager-plugin"
                    .into(),
            );
        }
        let mut args: Vec<String> = [
            "ssm",
            "start-session",
            "--profile",
            &target.profile,
            "--region",
            &target.region,
            "--target",
            instance_id,
        ]
        .map(Into::into)
        .into();
        if let Some(command) = command {
            args.extend([
                "--document-name".into(),
                "AWS-StartInteractiveCommand".into(),
                "--parameters".into(),
                serde_json::json!({ "command": [command] }).to_string(),
            ]);
        }
        Handover::Run {
            program: "aws".into(),
            args,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_runs_the_command_through_session_manager() {
        let backend = AwsBackend::new();
        let target = Target {
            profile: "p".into(),
            region: "eu-central-1".into(),
        };
        match backend.shell(&target, "i-1", Some("sudo docker exec -it web sh")) {
            Handover::Run { program, args } => {
                assert_eq!(program, "aws");
                assert_eq!(
                    args.last().unwrap(),
                    r#"{"command":["sudo docker exec -it web sh"]}"#
                );
                assert!(args.windows(2).any(|pair| pair == ["--target", "i-1"]));
            }
            Handover::Unsupported(reason) => assert!(reason.contains("Session Manager plugin")),
            Handover::Done => panic!("a shell always needs the terminal"),
        }
    }

    #[test]
    fn buckets_are_asked_in_their_region() {
        let target = Target {
            profile: "p".into(),
            region: "eu-central-1".into(),
        };
        let scope = Scope::Folder {
            bucket: "b".into(),
            region: "us-east-1".into(),
            prefix: String::new(),
        };
        assert_eq!(AwsBackend::scoped(&target, &scope).region, "us-east-1");
        assert_eq!(
            AwsBackend::scoped(&target, &Scope::Region).region,
            "eu-central-1"
        );
    }
}
