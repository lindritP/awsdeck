use std::{
    collections::{HashMap, HashSet},
    env,
    error::Error,
    fmt::Debug,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use aws_config::{BehaviorVersion, Region, SdkConfig, profile::ProfileFileCredentialsProvider};
use aws_credential_types::provider::error::CredentialsError;
use aws_sdk_ssm::{
    operation::get_command_invocation::GetCommandInvocationError,
    types::{
        CommandFilter, CommandFilterKey, CommandInvocationStatus, InstanceInformationStringFilter,
    },
};
use aws_sdk_sts::error::{ProvideErrorMetadata, SdkError};
use aws_smithy_types::{DateTime, error::display::DisplayErrorContext};
use jiff::{SignedDuration, Timestamp};

use super::{Backend, BackendError, Handover, Identity};
use crate::{
    health, host,
    model::{
        BackupJob, CommandRun, Deployment, Health, Host, LogLine, Release, Server, StoredObject,
        Target,
    },
    profiles::{self, Profile, ProfileKind},
    project::{Deploy, InstanceSelector},
};

/// How long a command on the server may take before awsdeck gives up waiting.
const COMMAND_WAIT: Duration = Duration::from_secs(50);
const COMMAND_POLL: Duration = Duration::from_millis(700);
/// How many runs of the deploy document the dashboard shows.
const DEPLOYMENTS: usize = 10;
const RELEASES: usize = 20;

/// Talks to AWS with the credentials of the user's profiles.
#[derive(Debug)]
pub struct AwsBackend {
    /// One SDK config per profile and region; it caches the credentials.
    configs: Mutex<HashMap<(String, String), SdkConfig>>,
    http: reqwest::Client,
}

impl Default for AwsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AwsBackend {
    pub fn new() -> Self {
        Self {
            configs: Mutex::default(),
            http: health::client(),
        }
    }

    async fn sdk_config(&self, profile: &str, region: &str) -> SdkConfig {
        let key = (profile.to_owned(), region.to_owned());
        if let Some(config) = self.lock().get(&key) {
            return config.clone();
        }
        let config = aws_config::defaults(BehaviorVersion::latest())
            .profile_name(profile)
            // explicitly from the profile: the default chain would prefer AWS_ACCESS_KEY_ID & co. over every profile
            .credentials_provider(
                ProfileFileCredentialsProvider::builder()
                    .profile_name(profile)
                    .build(),
            )
            .region(Region::new(region.to_owned()))
            .load()
            .await;
        self.lock().insert(key, config.clone());
        config
    }

    async fn config(&self, target: &Target) -> SdkConfig {
        self.sdk_config(&target.profile, &target.region).await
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

    /// Turns an SDK error into what the user can do about it.
    fn error<E, R>(profile: &str, error: SdkError<E, R>) -> BackendError
    where
        E: ProvideErrorMetadata + Error + Send + Sync + 'static,
        R: Debug + Send + Sync + 'static,
    {
        let sso = Self::kind(profile) == Some(ProfileKind::Sso);
        match error.code() {
            Some("ExpiredToken" | "ExpiredTokenException") if sso => BackendError::LoginRequired,
            Some(
                code @ ("InvalidClientTokenId"
                | "ExpiredToken"
                | "ExpiredTokenException"
                | "UnrecognizedClientException"
                | "SignatureDoesNotMatch"),
            ) => BackendError::NoCredentials(format!(
                "AWS rejects the credentials of this profile ({code}): the access key is invalid, \
                 deactivated or expired"
            )),
            Some(code) => BackendError::Other(format!(
                "{code}: {}",
                error.message().unwrap_or("no details")
            )),
            None => classify(&error, sso),
        }
    }

    /// Runs `script` on the instance with `AWS-RunShellScript` and waits for its output.
    async fn run_script(
        &self,
        target: &Target,
        instance_id: &str,
        script: &str,
        comment: &str,
    ) -> Result<String, BackendError> {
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
            .map_err(|error| Self::error(&target.profile, error))?;
        let command_id = sent
            .command()
            .and_then(|command| command.command_id())
            .ok_or_else(|| BackendError::Other("SSM returned no command ID".into()))?;

        let deadline = Instant::now() + COMMAND_WAIT;
        loop {
            tokio::time::sleep(COMMAND_POLL).await;
            let run = self.command_run(target, command_id, instance_id).await?;
            if run.finished {
                return if run.succeeded() {
                    Ok(run.output)
                } else {
                    let tail: String = run
                        .output
                        .lines()
                        .rev()
                        .take(3)
                        .collect::<Vec<_>>()
                        .join(" / ");
                    Err(BackendError::Other(format!(
                        "command on the server: {}: {tail}",
                        run.status
                    )))
                };
            }
            if Instant::now() > deadline {
                return Err(BackendError::Other(format!(
                    "the server did not answer within {} s",
                    COMMAND_WAIT.as_secs()
                )));
            }
        }
    }
}

fn timestamp(time: &DateTime) -> Timestamp {
    Timestamp::new(time.secs(), time.subsec_nanos() as i32).unwrap_or(Timestamp::UNIX_EPOCH)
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
        let config = self.sdk_config(profile, region).await;
        let output = aws_sdk_sts::Client::new(&config)
            .get_caller_identity()
            .send()
            .await
            .map_err(|error| Self::error(profile, error))?;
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

    async fn server(
        &self,
        target: &Target,
        selector: &InstanceSelector,
    ) -> Result<Server, BackendError> {
        let config = self.config(target).await;
        let ec2 = aws_sdk_ec2::Client::new(&config);
        let request = match selector {
            InstanceSelector::Id(id) => ec2.describe_instances().instance_ids(id),
            InstanceSelector::Tag { key, value } => ec2.describe_instances().filters(
                aws_sdk_ec2::types::Filter::builder()
                    .name(format!("tag:{key}"))
                    .values(value)
                    .build(),
            ),
        };
        let output = request
            .send()
            .await
            .map_err(|error| Self::error(&target.profile, error))?;
        let state = |instance: &aws_sdk_ec2::types::Instance| {
            instance
                .state()
                .and_then(|state| state.name())
                .map(|name| name.as_str().to_owned())
                .unwrap_or_default()
        };
        // a replaced server stays visible as terminated for a while
        let instance = output
            .reservations()
            .iter()
            .flat_map(|reservation| reservation.instances())
            .filter(|instance| state(instance) != "terminated")
            .max_by_key(|instance| instance.launch_time().map(DateTime::secs))
            .ok_or_else(|| BackendError::Other(format!("no instance matches {selector}")))?;
        let instance_id = instance.instance_id().unwrap_or_default().to_owned();

        let ssm = aws_sdk_ssm::Client::new(&config);
        let filter = InstanceInformationStringFilter::builder()
            .key("InstanceIds")
            .values(&instance_id)
            .build()
            .map_err(|error| BackendError::Other(error.to_string()))?;
        let information = ssm
            .describe_instance_information()
            .filters(filter)
            .send()
            .await
            .map_err(|error| Self::error(&target.profile, error))?;

        Ok(Server {
            name: instance
                .tags()
                .iter()
                .find(|tag| tag.key() == Some("Name"))
                .and_then(|tag| tag.value())
                .map(ToOwned::to_owned),
            state: state(instance),
            instance_type: instance
                .instance_type()
                .map(|kind| kind.as_str().to_owned())
                .unwrap_or_default(),
            public_ip: instance.public_ip_address().map(ToOwned::to_owned),
            launched_at: instance.launch_time().map(timestamp),
            ssm_ping: information
                .instance_information_list()
                .first()
                .and_then(|info| info.ping_status())
                .map(|ping| ping.as_str().to_owned()),
            instance_id,
        })
    }

    async fn host(
        &self,
        target: &Target,
        instance_id: &str,
        compose_project: Option<&str>,
    ) -> Result<Host, BackendError> {
        let output = self
            .run_script(target, instance_id, host::STATUS_SCRIPT, "awsdeck: status")
            .await?;
        Ok(host::parse_status(&output, compose_project))
    }

    async fn releases(
        &self,
        target: &Target,
        deploy: &Deploy,
    ) -> Result<Vec<Release>, BackendError> {
        let ecr = aws_sdk_ecr::Client::new(&self.config(target).await);
        let mut tags: HashMap<String, (Timestamp, HashSet<&str>)> = HashMap::new();
        for repository in &deploy.ecr_repositories {
            let images = ecr
                .describe_images()
                .repository_name(repository)
                .into_paginator()
                .items()
                .send()
                .try_collect()
                .await
                .map_err(|error| Self::error(&target.profile, error))?;
            for image in images {
                let pushed_at = image
                    .image_pushed_at()
                    .map_or(Timestamp::UNIX_EPOCH, timestamp);
                for tag in image.image_tags() {
                    if deploy.ignore_tags.contains(tag) {
                        continue;
                    }
                    let entry = tags
                        .entry(tag.clone())
                        .or_insert((pushed_at, HashSet::new()));
                    entry.0 = entry.0.max(pushed_at);
                    entry.1.insert(repository);
                }
            }
        }
        let mut releases: Vec<Release> = tags
            .into_iter()
            .map(|(tag, (pushed_at, repositories))| Release {
                complete: repositories.len() == deploy.ecr_repositories.len(),
                repositories: repositories.len(),
                pushed_at,
                tag,
            })
            .collect();
        releases.sort_by_key(|release| std::cmp::Reverse(release.pushed_at));
        releases.truncate(RELEASES);
        Ok(releases)
    }

    async fn deployments(
        &self,
        target: &Target,
        deploy: &Deploy,
    ) -> Result<Vec<Deployment>, BackendError> {
        let ssm = aws_sdk_ssm::Client::new(&self.config(target).await);
        let filter = CommandFilter::builder()
            .key(CommandFilterKey::DocumentName)
            .value(&deploy.ssm_document)
            .build()
            .map_err(|error| BackendError::Other(error.to_string()))?;
        // the pages are not sorted by time, so all of them are needed
        let mut invocations = ssm
            .list_command_invocations()
            .filters(filter)
            .into_paginator()
            .items()
            .send()
            .try_collect()
            .await
            .map_err(|error| Self::error(&target.profile, error))?;
        invocations.sort_by_key(|invocation| {
            std::cmp::Reverse(invocation.requested_date_time().map(DateTime::secs))
        });
        invocations.truncate(DEPLOYMENTS);

        let mut deployments = Vec::with_capacity(invocations.len());
        for invocation in invocations {
            let command_id = invocation.command_id().unwrap_or_default().to_owned();
            // the parameters are only part of the command, not of its invocations
            let release = ssm
                .list_commands()
                .command_id(&command_id)
                .send()
                .await
                .ok()
                .and_then(|output| {
                    output
                        .commands()
                        .first()?
                        .parameters()?
                        .get(&deploy.parameter)?
                        .first()
                        .cloned()
                });
            deployments.push(Deployment {
                requested_at: invocation
                    .requested_date_time()
                    .map_or(Timestamp::UNIX_EPOCH, timestamp),
                status: invocation
                    .status()
                    .map(|status| status.as_str().to_owned())
                    .unwrap_or_default(),
                comment: invocation
                    .comment()
                    .filter(|c| !c.is_empty())
                    .map(ToOwned::to_owned),
                release,
                command_id,
            });
        }
        Ok(deployments)
    }

    async fn newest_object(
        &self,
        target: &Target,
        bucket: &str,
        prefix: &str,
    ) -> Result<Option<StoredObject>, BackendError> {
        let s3 = aws_sdk_s3::Client::new(&self.config(target).await);
        let mut pages = s3
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .into_paginator()
            .send();
        let mut newest: Option<StoredObject> = None;
        while let Some(page) = pages.next().await {
            let page = page.map_err(|error| Self::error(&target.profile, error))?;
            for object in page.contents() {
                let last_modified = object
                    .last_modified()
                    .map_or(Timestamp::UNIX_EPOCH, timestamp);
                if newest
                    .as_ref()
                    .is_none_or(|n| last_modified > n.last_modified)
                {
                    newest = Some(StoredObject {
                        key: object.key().unwrap_or_default().to_owned(),
                        last_modified,
                        size: object.size().unwrap_or_default().max(0) as u64,
                    });
                }
            }
        }
        Ok(newest)
    }

    async fn backup_jobs(
        &self,
        target: &Target,
        vault: &str,
    ) -> Result<Vec<BackupJob>, BackendError> {
        let backup = aws_sdk_backup::Client::new(&self.config(target).await);
        let since = Timestamp::now() - SignedDuration::from_hours(72);
        let output = backup
            .list_backup_jobs()
            .by_backup_vault_name(vault)
            .by_created_after(DateTime::from_secs(since.as_second()))
            .send()
            .await
            .map_err(|error| Self::error(&target.profile, error))?;
        let mut jobs: Vec<BackupJob> = output
            .backup_jobs()
            .iter()
            .map(|job| BackupJob {
                state: job
                    .state()
                    .map(|s| s.as_str().to_owned())
                    .unwrap_or_default(),
                created_at: job.creation_date().map_or(Timestamp::UNIX_EPOCH, timestamp),
                completed_at: job.completion_date().map(timestamp),
                resource_type: job.resource_type().map(ToOwned::to_owned),
            })
            .collect();
        jobs.sort_by_key(|job| std::cmp::Reverse(job.created_at));
        Ok(jobs)
    }

    async fn health(&self, url: &str, expect: Option<&str>) -> Health {
        health::check(&self.http, url, expect).await
    }

    async fn logs(
        &self,
        target: &Target,
        instance_id: &str,
        container: &str,
        since: Option<Timestamp>,
    ) -> Result<Vec<LogLine>, BackendError> {
        // the newest line again would be shown twice: start just after it
        let since = since.map(|at| {
            let after = at + SignedDuration::from_nanos(1);
            format!("{}.{:09}", after.as_second(), after.subsec_nanosecond())
        });
        let script = host::logs_script(container, since.as_deref()).map_err(BackendError::Other)?;
        let output = self
            .run_script(target, instance_id, &script, "awsdeck: logs")
            .await?;
        Ok(host::parse_logs(&output))
    }

    async fn start_deploy(
        &self,
        target: &Target,
        instance_id: &str,
        deploy: &Deploy,
        release: &str,
    ) -> Result<String, BackendError> {
        let ssm = aws_sdk_ssm::Client::new(&self.config(target).await);
        let output = ssm
            .send_command()
            .document_name(&deploy.ssm_document)
            .instance_ids(instance_id)
            .parameters(&deploy.parameter, vec![release.to_owned()])
            .comment("awsdeck redeploy")
            .send()
            .await
            .map_err(|error| Self::error(&target.profile, error))?;
        output
            .command()
            .and_then(|command| command.command_id())
            .map(ToOwned::to_owned)
            .ok_or_else(|| BackendError::Other("SSM returned no command ID".into()))
    }

    async fn command_run(
        &self,
        target: &Target,
        command_id: &str,
        instance_id: &str,
    ) -> Result<CommandRun, BackendError> {
        let ssm = aws_sdk_ssm::Client::new(&self.config(target).await);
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
                return Ok(CommandRun {
                    status: "Pending".into(),
                    output: String::new(),
                    finished: false,
                });
            }
            Err(error) => return Err(Self::error(&target.profile, error)),
        };
        let status = output
            .status()
            .cloned()
            .unwrap_or(CommandInvocationStatus::Pending);
        let mut text = output
            .standard_output_content()
            .unwrap_or_default()
            .to_owned();
        let errors = output.standard_error_content().unwrap_or_default();
        if !errors.trim().is_empty() {
            text.push_str(errors);
        }
        Ok(CommandRun {
            finished: !matches!(
                status,
                CommandInvocationStatus::Pending
                    | CommandInvocationStatus::InProgress
                    | CommandInvocationStatus::Delayed
                    | CommandInvocationStatus::Cancelling
            ),
            status: status.as_str().to_owned(),
            output: text,
        })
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

/// Turns an SDK error without an AWS error code into what the user can do about it.
fn classify(error: &(dyn Error + 'static), sso: bool) -> BackendError {
    let message = DisplayErrorContext(error).to_string();
    let mut current = Some(error);
    while let Some(error) = current {
        if let Some(credentials) = error.downcast_ref::<CredentialsError>() {
            return match credentials {
                CredentialsError::ProviderTimedOut(_) => BackendError::Other(message),
                CredentialsError::InvalidConfiguration(_) => BackendError::NoCredentials(message),
                _ if sso => BackendError::LoginRequired,
                _ => BackendError::NoCredentials(message),
            };
        }
        current = error.source();
    }
    BackendError::Other(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, thiserror::Error)]
    #[error("dispatch failure")]
    struct Wrapper(#[source] CredentialsError);

    #[test]
    fn expired_sso_needs_a_login() {
        let error = Wrapper(CredentialsError::provider_error(
            "the SSO token has expired",
        ));
        assert_eq!(classify(&error, true), BackendError::LoginRequired);
    }

    #[test]
    fn missing_keys_are_no_login_problem() {
        let error = Wrapper(CredentialsError::not_loaded("no keys"));
        assert!(matches!(
            classify(&error, false),
            BackendError::NoCredentials(_)
        ));
    }

    #[test]
    fn broken_profile_is_reported_even_for_sso() {
        let error = Wrapper(CredentialsError::invalid_configuration(
            "missing sso_region",
        ));
        assert!(
            matches!(classify(&error, true), BackendError::NoCredentials(m) if m.contains("sso_region"))
        );
    }

    #[test]
    fn other_errors_keep_their_message() {
        let error = std::io::Error::other("connection refused");
        assert!(
            matches!(classify(&error, true), BackendError::Other(m) if m.starts_with("connection refused"))
        );
    }

    #[test]
    fn shell_runs_the_command_through_session_manager() {
        let backend = AwsBackend::new();
        let target = Target {
            profile: "p".into(),
            region: "eu-central-1".into(),
        };
        match backend.shell(&target, "i-1", Some("sudo -iu ec2-user")) {
            Handover::Run { program, args } => {
                assert_eq!(program, "aws");
                assert_eq!(args.last().unwrap(), r#"{"command":["sudo -iu ec2-user"]}"#);
                assert!(args.windows(2).any(|pair| pair == ["--target", "i-1"]));
            }
            Handover::Unsupported(reason) => assert!(reason.contains("Session Manager plugin")),
            Handover::Done => panic!("a shell always needs the terminal"),
        }
    }
}
