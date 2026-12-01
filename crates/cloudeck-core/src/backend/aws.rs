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
    model::{LogLine, LogSource, Outcome, Shell, Target},
    paths,
    profiles::{self, Profile, ProfileKind},
    resource::{Action, Cell, Details, Item, Kind, Page, Scope, Tone},
    services::{
        backup, cell_details, cloudfront, costs, dynamodb, ec2, ecr, ecs, eks, elb, iam, lambda,
        logs, rds, route53, s3, secrets, sns, sqs, ssm, tags,
    },
};

/// How long a script on an instance may take before cloudeck gives up waiting.
const COMMAND_WAIT: Duration = Duration::from_secs(50);
const COMMAND_POLL: Duration = Duration::from_millis(700);

/// Talks to AWS with the credentials of the user's profiles.
#[derive(Debug, Default)]
pub struct AwsBackend {
    /// One SDK config per profile and region; it caches the credentials.
    configs: Mutex<HashMap<(String, String), SdkConfig>>,
    task_definitions: ecs::TaskDefinitions,
    costs: costs::Cache,
}

impl AwsBackend {
    pub fn new() -> Self {
        Self {
            costs: costs::Cache::new(paths::cache_dir().map(|dir| dir.join("costs"))),
            ..Self::default()
        }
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

    async fn iam(&self, target: &Target) -> aws_sdk_iam::Client {
        aws_sdk_iam::Client::new(&self.config(target).await)
    }

    async fn rds(&self, target: &Target) -> aws_sdk_rds::Client {
        aws_sdk_rds::Client::new(&self.config(target).await)
    }

    async fn ecs(&self, target: &Target) -> aws_sdk_ecs::Client {
        aws_sdk_ecs::Client::new(&self.config(target).await)
    }

    async fn route53(&self, target: &Target) -> aws_sdk_route53::Client {
        aws_sdk_route53::Client::new(&self.config(target).await)
    }

    async fn backup(&self, target: &Target) -> aws_sdk_backup::Client {
        aws_sdk_backup::Client::new(&self.config(target).await)
    }

    async fn tagging(&self, target: &Target) -> aws_sdk_resourcegroupstagging::Client {
        aws_sdk_resourcegroupstagging::Client::new(&self.config(target).await)
    }

    async fn dynamodb(&self, target: &Target) -> aws_sdk_dynamodb::Client {
        aws_sdk_dynamodb::Client::new(&self.config(target).await)
    }

    async fn sqs(&self, target: &Target) -> aws_sdk_sqs::Client {
        aws_sdk_sqs::Client::new(&self.config(target).await)
    }

    async fn sns(&self, target: &Target) -> aws_sdk_sns::Client {
        aws_sdk_sns::Client::new(&self.config(target).await)
    }

    async fn eks(&self, target: &Target) -> aws_sdk_eks::Client {
        aws_sdk_eks::Client::new(&self.config(target).await)
    }

    async fn elb(&self, target: &Target) -> aws_sdk_elasticloadbalancingv2::Client {
        aws_sdk_elasticloadbalancingv2::Client::new(&self.config(target).await)
    }

    async fn secrets(&self, target: &Target) -> aws_sdk_secretsmanager::Client {
        aws_sdk_secretsmanager::Client::new(&self.config(target).await)
    }

    /// CloudFront is global; its API is in us-east-1.
    async fn cloudfront(&self, target: &Target) -> aws_sdk_cloudfront::Client {
        aws_sdk_cloudfront::Client::new(&self.config(&target.in_region("us-east-1")).await)
    }

    /// `aws eks update-kubeconfig`: writes the cluster into `~/.kube/config`, as the AWS CLI does it.
    async fn update_kubeconfig(
        &self,
        target: &Target,
        cluster: &str,
    ) -> Result<Outcome, BackendError> {
        let output = tokio::process::Command::new("aws")
            .args(["eks", "update-kubeconfig", "--name", cluster])
            .args(["--profile", &target.profile, "--region", &target.region])
            .env("AWS_PAGER", "")
            .output()
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => BackendError::Other(
                    "the kubeconfig needs the AWS CLI v2: brew install awscli".into(),
                ),
                _ => BackendError::Other(format!("cannot run aws: {error}")),
            })?;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        if output.status.success() {
            Ok(Outcome::message(text(&output.stdout)))
        } else {
            Err(BackendError::Other(text(&output.stderr)))
        }
    }

    /// Cost Explorer has a single endpoint, in us-east-1.
    async fn cost_explorer(&self, target: &Target) -> aws_sdk_costexplorer::Client {
        aws_sdk_costexplorer::Client::new(&self.config(&target.in_region("us-east-1")).await)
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
                "cloudeck: containers",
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
            Kind::IamUsers => iam::users(&self.iam(&target).await, token, &errors).await,
            Kind::IamRoles => iam::roles(&self.iam(&target).await, token, &errors).await,
            Kind::IamPolicies => iam::policies(&self.iam(&target).await, token, &errors).await,
            Kind::IamAttachedPolicies => {
                iam::attached(&self.iam(&target).await, scope, &errors).await
            }
            Kind::IamAccessKeys => iam::access_keys(&self.iam(&target).await, scope, &errors).await,
            Kind::RdsInstances => rds::instances(&self.rds(&target).await, token, &errors).await,
            Kind::RdsSnapshots => {
                rds::snapshots(&self.rds(&target).await, scope, token, &errors).await
            }
            Kind::EcsClusters => ecs::clusters(&self.ecs(&target).await, token, &errors).await,
            Kind::EcsServices => {
                ecs::services(
                    &self.ecs(&target).await,
                    &self.task_definitions,
                    scope,
                    token,
                    &errors,
                )
                .await
            }
            Kind::EcsTasks => {
                ecs::tasks(
                    &self.ecs(&target).await,
                    &self.task_definitions,
                    scope,
                    &errors,
                )
                .await
            }
            Kind::Route53Zones => {
                route53::zones(&self.route53(&target).await, token, &errors).await
            }
            Kind::Route53Records => {
                route53::records(&self.route53(&target).await, scope, token, &errors).await
            }
            Kind::BackupVaults => backup::vaults(&self.backup(&target).await, token, &errors).await,
            Kind::BackupRecoveryPoints => {
                backup::recovery_points(&self.backup(&target).await, scope, token, &errors).await
            }
            Kind::BackupJobs => backup::jobs(&self.backup(&target).await, token, &errors).await,
            Kind::DynamoTables => {
                dynamodb::tables(&self.dynamodb(&target).await, token, &errors).await
            }
            Kind::DynamoItems => {
                dynamodb::items(&self.dynamodb(&target).await, scope, token, &errors).await
            }
            Kind::SqsQueues => sqs::queues(&self.sqs(&target).await, token, &errors).await,
            Kind::SnsTopics => sns::topics(&self.sns(&target).await, token, &errors).await,
            Kind::SnsSubscriptions => {
                sns::subscriptions(&self.sns(&target).await, scope, token, &errors).await
            }
            Kind::EksClusters => eks::clusters(&self.eks(&target).await, token, &errors).await,
            Kind::EksNodeGroups => {
                eks::node_groups(&self.eks(&target).await, scope, token, &errors).await
            }
            Kind::LoadBalancers => {
                elb::load_balancers(&self.elb(&target).await, token, &errors).await
            }
            Kind::TargetGroups => {
                elb::target_groups(&self.elb(&target).await, scope, token, &errors).await
            }
            Kind::Targets => elb::targets(&self.elb(&target).await, scope, &errors).await,
            Kind::Secrets => secrets::secrets(&self.secrets(&target).await, token, &errors).await,
            Kind::Distributions => {
                cloudfront::distributions(&self.cloudfront(&target).await, token, &errors).await
            }
            Kind::Invalidations => {
                cloudfront::invalidations(&self.cloudfront(&target).await, scope, token, &errors)
                    .await
            }
            Kind::TagKeys => tags::keys(&self.tagging(&target).await, token, &errors).await,
            Kind::TagValues => {
                tags::values(&self.tagging(&target).await, scope, token, &errors).await
            }
            Kind::TaggedResources => {
                tags::resources(&self.tagging(&target).await, scope, token, &errors).await
            }
            Kind::CostMonths | Kind::CostServices | Kind::CostTags | Kind::CostTagValues => {
                costs::list(
                    &self.cost_explorer(&target).await,
                    &self.costs,
                    &target.profile,
                    kind,
                    scope,
                    &errors,
                )
                .await
            }
        }
    }

    fn forget_cached(&self, target: &Target, kind: Kind, scope: &Scope) {
        let today = costs::today(Timestamp::now());
        if let Some(name) = costs::cache_name(&target.profile, kind, scope, today) {
            self.costs.forget(&name);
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
            // what the list shows is all there is; Cost Explorer would charge for more
            Kind::Ec2Containers
            | Kind::CostMonths
            | Kind::CostServices
            | Kind::CostTags
            | Kind::CostTagValues
            | Kind::TagKeys
            | Kind::TagValues
            | Kind::TaggedResources => Ok(cell_details(kind, item)),
            Kind::IamUsers
            | Kind::IamRoles
            | Kind::IamPolicies
            | Kind::IamAttachedPolicies
            | Kind::IamAccessKeys => {
                iam::describe(&self.iam(&target).await, kind, scope, item, &errors).await
            }
            Kind::RdsInstances | Kind::RdsSnapshots => {
                rds::describe(&self.rds(&target).await, kind, item, &errors).await
            }
            Kind::DynamoTables | Kind::DynamoItems => {
                dynamodb::describe(&self.dynamodb(&target).await, kind, item, &errors).await
            }
            Kind::SqsQueues => sqs::describe(&self.sqs(&target).await, item, &errors).await,
            Kind::SnsTopics | Kind::SnsSubscriptions => {
                sns::describe(&self.sns(&target).await, kind, item, &errors).await
            }
            Kind::EksClusters | Kind::EksNodeGroups => {
                eks::describe(&self.eks(&target).await, kind, scope, item, &errors).await
            }
            Kind::LoadBalancers | Kind::TargetGroups | Kind::Targets => {
                elb::describe(&self.elb(&target).await, kind, item, &errors).await
            }
            Kind::Secrets => secrets::describe(&self.secrets(&target).await, item, &errors).await,
            Kind::Distributions | Kind::Invalidations => {
                cloudfront::describe(&self.cloudfront(&target).await, kind, scope, item, &errors)
                    .await
            }
            Kind::EcsClusters | Kind::EcsServices | Kind::EcsTasks => {
                ecs::describe(&self.ecs(&target).await, kind, scope, item, &errors).await
            }
            Kind::Route53Zones | Kind::Route53Records => {
                route53::describe(&self.route53(&target).await, kind, scope, item, &errors).await
            }
            Kind::BackupVaults | Kind::BackupRecoveryPoints | Kind::BackupJobs => {
                backup::describe(&self.backup(&target).await, kind, scope, item, &errors).await
            }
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
            Kind::IamUsers
            | Kind::IamRoles
            | Kind::IamPolicies
            | Kind::IamAttachedPolicies
            | Kind::IamAccessKeys => {
                iam::act(
                    &self.iam(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::RdsInstances | Kind::RdsSnapshots => {
                rds::act(
                    &self.rds(&target).await,
                    kind,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::EcsClusters | Kind::EcsServices | Kind::EcsTasks => {
                ecs::act(
                    &self.ecs(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::Route53Zones | Kind::Route53Records => {
                route53::act(
                    &self.route53(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::BackupVaults | Kind::BackupRecoveryPoints | Kind::BackupJobs => {
                backup::act(
                    &self.backup(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    &errors,
                )
                .await
            }
            Kind::DynamoTables | Kind::DynamoItems => {
                dynamodb::act(&self.dynamodb(&target).await, scope, item, action, &errors).await
            }
            Kind::SqsQueues => {
                sqs::act(&self.sqs(&target).await, item, action, inputs, &errors).await
            }
            Kind::SnsTopics | Kind::SnsSubscriptions => {
                sns::act(&self.sns(&target).await, item, action, inputs, &errors).await
            }
            Kind::EksClusters if action == Action::UpdateKubeconfig => {
                self.update_kubeconfig(&target, &item.id).await
            }
            Kind::EksClusters | Kind::EksNodeGroups => {
                eks::act(
                    &self.eks(&target).await,
                    kind,
                    scope,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::Secrets => {
                secrets::act(&self.secrets(&target).await, item, action, inputs, &errors).await
            }
            Kind::Distributions | Kind::Invalidations => {
                cloudfront::act(
                    &self.cloudfront(&target).await,
                    item,
                    action,
                    inputs,
                    &errors,
                )
                .await
            }
            Kind::LoadBalancers
            | Kind::TargetGroups
            | Kind::Targets
            | Kind::CostMonths
            | Kind::CostServices
            | Kind::CostTags
            | Kind::CostTagValues
            | Kind::TagKeys
            | Kind::TagValues
            | Kind::TaggedResources => Err(BackendError::Other(format!(
                "{action:?} is not possible for {kind:?}"
            ))),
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
                    .run_script(target, instance, &script, "cloudeck: logs")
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

    fn shell(&self, target: &Target, shell: &Shell) -> Handover {
        if !on_path("session-manager-plugin") {
            return Handover::Unsupported(
                "the Session Manager plugin is missing: brew install --cask session-manager-plugin"
                    .into(),
            );
        }
        Handover::Run {
            program: "aws".into(),
            args: shell_args(target, shell),
        }
    }
}

/// The arguments of `aws` for a shell: Session Manager on an instance, or ECS Exec into a container.
fn shell_args(target: &Target, shell: &Shell) -> Vec<String> {
    let mut args: Vec<String> = match shell {
        Shell::Instance { id, command } => {
            let mut args: Vec<String> = ["ssm", "start-session", "--target", id]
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
            args
        }
        Shell::Task {
            cluster,
            task,
            container,
        } => [
            "ecs",
            "execute-command",
            "--cluster",
            cluster,
            "--task",
            task,
            "--container",
            container,
            "--interactive",
            "--command",
            "/bin/sh",
        ]
        .map(Into::into)
        .into(),
    };
    args.extend([
        "--profile".into(),
        target.profile.clone(),
        "--region".into(),
        target.region.clone(),
    ]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells_through_session_manager_and_ecs_exec() {
        let target = Target {
            profile: "p".into(),
            region: "eu-central-1".into(),
        };
        let args = shell_args(
            &target,
            &Shell::Instance {
                id: "i-1".into(),
                command: Some("sudo docker exec -it web sh".into()),
            },
        );
        assert!(args.windows(2).any(|pair| pair == ["--target", "i-1"]));
        assert!(args.contains(&r#"{"command":["sudo docker exec -it web sh"]}"#.to_owned()));
        let args = shell_args(
            &target,
            &Shell::Task {
                cluster: "c".into(),
                task: "t".into(),
                container: "api".into(),
            },
        );
        assert_eq!(args[..2], ["ecs", "execute-command"]);
        assert!(args.windows(2).any(|pair| pair == ["--container", "api"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--region", "eu-central-1"])
        );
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
