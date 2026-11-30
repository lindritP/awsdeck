//! Turning SDK errors into what the user can do about them. All SDK crates share these error types.

use std::{error::Error, fmt::Debug};

use aws_credential_types::provider::error::CredentialsError;
pub use aws_sdk_sts::error::{ProvideErrorMetadata, SdkError};
use aws_smithy_types::error::display::DisplayErrorContext;

use crate::backend::BackendError;

#[derive(Debug, Clone, Copy)]
pub struct Errors {
    /// The profile uses SSO, so missing credentials mean: log in.
    pub sso: bool,
}

impl Errors {
    pub fn sdk<E, R>(&self, error: SdkError<E, R>) -> BackendError
    where
        E: ProvideErrorMetadata + Error + Send + Sync + 'static,
        R: Debug + Send + Sync + 'static,
    {
        match error.code() {
            Some("ExpiredToken" | "ExpiredTokenException") if self.sso => {
                BackendError::LoginRequired
            }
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
            None => classify(&error, self.sso),
        }
    }
}

/// An error without an AWS error code: no credentials, no network, a timeout.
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
