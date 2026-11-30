//! Everything cloudeck asks of AWS goes through [`Backend`]: [`AwsBackend`] talks to AWS, [`DemoBackend`] makes data
//! up for `--demo` and the tests.

mod aws;
mod demo;

use async_trait::async_trait;
use jiff::Timestamp;
use tokio::sync::mpsc::UnboundedReceiver;

pub use self::{aws::AwsBackend, demo::DemoBackend};
use crate::{
    model::{LogLine, LogSource, Outcome, Shell, Target},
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

/// The events of a Live Tail session, as they come.
pub type Tail = UnboundedReceiver<Result<Vec<LogLine>, BackendError>>;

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

    /// Forgets what is kept of a list on disk, so the next read asks AWS again (Cost Explorer).
    fn forget_cached(&self, _target: &Target, _kind: Kind, _scope: &Scope) {}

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

    /// Log lines after `since`; the first time (no `since`) the newest ones, for CloudWatch from `start` on. `pattern`
    /// is a CloudWatch filter pattern.
    async fn logs(
        &self,
        target: &Target,
        source: &LogSource,
        since: Option<Timestamp>,
        start: Timestamp,
        pattern: Option<&str>,
    ) -> Result<Vec<LogLine>, BackendError>;

    /// A CloudWatch Live Tail session on a log group: batches of events until the receiver is dropped.
    async fn live_tail(&self, target: &Target, group: &str) -> Result<Tail, BackendError>;

    /// A shell on an instance through Session Manager, or in a container through ECS Exec.
    fn shell(&self, target: &Target, shell: &Shell) -> Handover;
}
