//! Everything awsdeck asks of AWS goes through [`Backend`]: [`AwsBackend`] talks to AWS, [`DemoBackend`] makes data
//! up for `--demo` and the tests.

mod aws;
mod demo;

use async_trait::async_trait;
use jiff::Timestamp;

pub use self::{aws::AwsBackend, demo::DemoBackend};
use crate::{
    model::{
        BackupJob, CommandRun, Deployment, Health, Host, LogLine, Release, Server, StoredObject,
        Target,
    },
    profiles::Profile,
    project::{Deploy, InstanceSelector},
};

/// Who the credentials of a profile belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub account: String,
    pub arn: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BackendError {
    #[error("the SSO session has expired or was never started")]
    LoginRequired,
    #[error("no credentials: {0}")]
    NoCredentials(String),
    #[error("{0}")]
    Other(String),
}

/// A program that needs the terminal, e.g. `aws sso login` or a shell on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handover {
    /// Run this program with the terminal handed over to it.
    Run { program: String, args: Vec<String> },
    /// Nothing to run, already done.
    Done,
    /// Not possible, for this reason.
    Unsupported(String),
}

#[async_trait]
pub trait Backend: Send + Sync {
    fn profiles(&self) -> Vec<Profile>;

    async fn identity(&self, profile: &str, region: &str) -> Result<Identity, BackendError>;

    fn login(&self, profile: &str) -> Handover;

    /// Called after a login, so the next request picks up the new credentials.
    fn forget_credentials(&self, profile: &str);

    async fn server(
        &self,
        target: &Target,
        selector: &InstanceSelector,
    ) -> Result<Server, BackendError>;

    /// Runs the status script on the server.
    async fn host(
        &self,
        target: &Target,
        instance_id: &str,
        compose_project: Option<&str>,
    ) -> Result<Host, BackendError>;

    /// The releases in ECR, newest first.
    async fn releases(
        &self,
        target: &Target,
        deploy: &Deploy,
    ) -> Result<Vec<Release>, BackendError>;

    /// The recent runs of the deploy document, newest first.
    async fn deployments(
        &self,
        target: &Target,
        deploy: &Deploy,
    ) -> Result<Vec<Deployment>, BackendError>;

    async fn newest_object(
        &self,
        target: &Target,
        bucket: &str,
        prefix: &str,
    ) -> Result<Option<StoredObject>, BackendError>;

    /// The jobs of the last days, newest first.
    async fn backup_jobs(
        &self,
        target: &Target,
        vault: &str,
    ) -> Result<Vec<BackupJob>, BackendError>;

    async fn health(&self, url: &str, expect: Option<&str>) -> Health;

    /// The last lines of a container's log, or the lines after `since`.
    async fn logs(
        &self,
        target: &Target,
        instance_id: &str,
        container: &str,
        since: Option<Timestamp>,
    ) -> Result<Vec<LogLine>, BackendError>;

    /// Starts the deploy document; returns the SSM command ID.
    async fn start_deploy(
        &self,
        target: &Target,
        instance_id: &str,
        deploy: &Deploy,
        release: &str,
    ) -> Result<String, BackendError>;

    async fn command_run(
        &self,
        target: &Target,
        command_id: &str,
        instance_id: &str,
    ) -> Result<CommandRun, BackendError>;

    /// A shell on the server through Session Manager, running `command` if given.
    fn shell(&self, target: &Target, instance_id: &str, command: Option<&str>) -> Handover;
}
