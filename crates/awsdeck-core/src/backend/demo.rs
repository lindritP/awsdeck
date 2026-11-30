use std::{
    collections::HashSet,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;

use super::{Backend, BackendError, Identity, LoginStep};
use crate::profiles::{Profile, ProfileKind};

/// Made-up profiles and accounts for `--demo`: no AWS account needed.
#[derive(Debug)]
pub struct DemoBackend {
    /// `acme-staging` starts logged out, to show the login.
    logged_in: Mutex<HashSet<String>>,
    latency: Duration,
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new(Duration::from_millis(450))
    }
}

impl DemoBackend {
    pub const FIRST_PROFILE: &str = "acme-prod";
    /// Protected in demo mode, so the demo shows the badge.
    pub const PROTECTED: &str = "*prod*";

    pub fn new(latency: Duration) -> Self {
        Self {
            logged_in: Mutex::new(HashSet::from(["acme-prod".to_owned()])),
            latency,
        }
    }

    fn is_logged_in(&self, profile: &str) -> bool {
        self.logged_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(profile)
    }
}

#[async_trait]
impl Backend for DemoBackend {
    fn profiles(&self) -> Vec<Profile> {
        let profile = |name: &str, kind, region: &str| Profile {
            name: name.into(),
            kind,
            region: Some(region.into()),
        };
        vec![
            profile("acme-prod", ProfileKind::Sso, "eu-central-1"),
            profile("acme-staging", ProfileKind::Sso, "eu-central-1"),
            profile("sandbox", ProfileKind::Static, "us-east-1"),
        ]
    }

    async fn identity(&self, profile: &str, _region: &str) -> Result<Identity, BackendError> {
        tokio::time::sleep(self.latency).await;
        let (account, arn) = match profile {
            "acme-prod" | "acme-staging" if !self.is_logged_in(profile) => {
                return Err(BackendError::LoginRequired);
            }
            "acme-prod" => (
                "111122223333",
                "arn:aws:sts::111122223333:assumed-role/AWSReservedSSO_AdministratorAccess_0f1e2d3c4b5a6978/demo",
            ),
            "acme-staging" => (
                "444455556666",
                "arn:aws:sts::444455556666:assumed-role/AWSReservedSSO_PowerUserAccess_8a7b6c5d4e3f2a1b/demo",
            ),
            "sandbox" => ("777788889999", "arn:aws:iam::777788889999:user/demo"),
            _ => {
                return Err(BackendError::NoCredentials(format!(
                    "the demo has no profile {profile}"
                )));
            }
        };
        Ok(Identity {
            account: account.into(),
            arn: arn.into(),
        })
    }

    fn login(&self, profile: &str) -> LoginStep {
        self.logged_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(profile.to_owned());
        LoginStep::Done
    }

    fn forget_credentials(&self, _profile: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn staging_needs_a_login_first() {
        let demo = DemoBackend::new(Duration::ZERO);
        assert_eq!(
            demo.identity("acme-staging", "eu-central-1").await,
            Err(BackendError::LoginRequired)
        );
        assert_eq!(demo.login("acme-staging"), LoginStep::Done);
        let identity = demo.identity("acme-staging", "eu-central-1").await.unwrap();
        assert_eq!(identity.account, "444455556666");
    }

    #[tokio::test]
    async fn every_profile_has_an_account() {
        let demo = DemoBackend::new(Duration::ZERO);
        for profile in demo.profiles() {
            demo.login(&profile.name);
            assert!(
                demo.identity(&profile.name, "eu-central-1").await.is_ok(),
                "{}",
                profile.name
            );
        }
    }
}
