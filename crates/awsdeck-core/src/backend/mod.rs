//! Everything awsdeck asks of AWS goes through [`Backend`]: [`AwsBackend`] talks to AWS, [`DemoBackend`] makes data
//! up for `--demo` and the tests.

mod aws;
mod demo;

use async_trait::async_trait;

pub use self::{aws::AwsBackend, demo::DemoBackend};
use crate::profiles::Profile;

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

/// What it takes to log in to a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStep {
    /// Run this program with the terminal handed over to it, e.g. `aws sso login`.
    RunInTerminal { program: String, args: Vec<String> },
    /// Already done.
    Done,
    /// This kind of profile cannot log in.
    Unsupported(String),
}

#[async_trait]
pub trait Backend: Send + Sync {
    fn profiles(&self) -> Vec<Profile>;

    async fn identity(&self, profile: &str, region: &str) -> Result<Identity, BackendError>;

    fn login(&self, profile: &str) -> LoginStep;

    /// Called after a login, so the next request picks up the new credentials.
    fn forget_credentials(&self, profile: &str);
}
