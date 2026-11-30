//! Everything awsdeck asks of AWS goes through [`Backend`]: [`AwsBackend`] talks to AWS, [`DemoBackend`] makes data
//! up for `--demo` and the tests.

mod aws;
mod demo;

use async_trait::async_trait;
use jiff::Timestamp;

pub use self::{aws::AwsBackend, demo::DemoBackend};
use crate::{
    model::{LogLine, Outcome, Target},
    profiles::Profile,
    resource::{Action, Details, Item, Kind, Page, Scope},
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

/// A program that needs the terminal, e.g. `aws sso login` or a shell on an instance.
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

    /// One page of a list; `token` continues where the previous page ended.
    async fn list(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        token: Option<String>,
    ) -> Result<Page, BackendError>;

    async fn describe(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        item: &Item,
    ) -> Result<Details, BackendError>;

    /// The resource as AWS describes it, as JSON.
    async fn raw(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        item: &Item,
    ) -> Result<String, BackendError>;

    async fn act(
        &self,
        target: &Target,
        kind: Kind,
        scope: &Scope,
        item: &Item,
        action: Action,
        inputs: &[String],
    ) -> Result<Outcome, BackendError>;

    /// The last lines of a container's log on an instance, or the lines after `since`.
    async fn logs(
        &self,
        target: &Target,
        instance_id: &str,
        container: &str,
        since: Option<Timestamp>,
    ) -> Result<Vec<LogLine>, BackendError>;

    /// A shell on an instance through Session Manager, running `command` if given.
    fn shell(&self, target: &Target, instance_id: &str, command: Option<&str>) -> Handover;
}
