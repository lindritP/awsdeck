use std::{
    collections::HashMap,
    error::Error,
    sync::{Mutex, PoisonError},
};

use async_trait::async_trait;
use aws_config::{BehaviorVersion, Region, SdkConfig, profile::ProfileFileCredentialsProvider};
use aws_credential_types::provider::error::CredentialsError;
use aws_sdk_sts::error::ProvideErrorMetadata;
use aws_smithy_types::error::display::DisplayErrorContext;

use super::{Backend, BackendError, Identity, LoginStep};
use crate::profiles::{self, Profile, ProfileKind};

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

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), SdkConfig>> {
        self.configs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kind(profile: &str) -> Option<ProfileKind> {
        profiles::load()
            .into_iter()
            .find(|p| p.name == profile)
            .map(|p| p.kind)
    }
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
            .map_err(|error| {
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
                    _ => classify(&error, sso),
                }
            })?;
        Ok(Identity {
            account: output.account().unwrap_or_default().to_owned(),
            arn: output.arn().unwrap_or_default().to_owned(),
        })
    }

    fn login(&self, profile: &str) -> LoginStep {
        match Self::kind(profile) {
            Some(ProfileKind::Sso) => LoginStep::RunInTerminal {
                program: "aws".into(),
                args: ["sso", "login", "--profile", profile]
                    .map(Into::into)
                    .into(),
            },
            Some(kind) => LoginStep::Unsupported(format!(
                "profile {profile} uses {}, there is nothing to log in to",
                kind.label()
            )),
            None => {
                LoginStep::Unsupported(format!("there is no profile {profile} in ~/.aws/config"))
            }
        }
    }

    fn forget_credentials(&self, profile: &str) {
        self.lock().retain(|(name, _), _| name != profile);
    }
}

/// Turns an SDK error into what the user can do about it.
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
}
