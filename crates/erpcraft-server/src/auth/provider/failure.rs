// SPDX-License-Identifier: AGPL-3.0-only
//! [`ProviderFailure`]: what goes wrong between this server and a tenant's provider, told apart
//! for the log, and what a client is shown of it.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_oidc::{OidcError, OidcErrorKind};
use erpcraft_secrets::SecretError;
use thiserror::Error;

/// What the client sees while the provider is out of reach.
const UNREACHABLE_MESSAGE: &str =
    "Your organisation's sign-in service can't be reached right now. Try again in a moment.";

/// What the client sees when an administrator must act; the log says on what.
const NOT_SET_UP_MESSAGE: &str = "Signing in through your organisation is not set up correctly \
     on this server. Tell your administrator.";

/// Why the provider could not be used.
#[derive(Debug, Error)]
pub(crate) enum ProviderFailure {
    /// The tenant's provider is a directory, which is not signed in at in the browser; only
    /// reached when it was changed during a sign-in.
    #[error("the tenant's sign-in provider is a directory, not an OpenID Connect provider")]
    NotOpenIdConnect,
    /// The server does not know its own address, which the provider sends the browser back to.
    #[error("a tenant has a sign-in provider, but ERPCRAFT_PUBLIC_URL is not set")]
    NoPublicUrl,
    /// The server has no folder of secrets.
    #[error("a tenant has a sign-in provider, but ERPCRAFT_SECRETS_DIR is not set")]
    NoSecretsFolder,
    /// The client secret could not be read.
    #[error("the sign-in provider's client secret could not be read")]
    Secret(#[source] SecretError),
    /// The provider was out of reach, is set up wrongly, or refused the sign-in.
    #[error("the sign-in provider failed")]
    Oidc(#[source] OidcError),
}

impl ProviderFailure {
    /// Whether the provider answered and this one sign-in is refused, with nothing wrong in how
    /// either side is set up.
    pub(super) fn is_refusal(&self) -> bool {
        matches!(self, Self::Oidc(error) if error.kind() == OidcErrorKind::Refused)
    }

    /// What the client sees: `UNAVAILABLE` either way, with what to do.
    pub(crate) fn shown(&self) -> ApiError {
        let message = match self {
            Self::Oidc(error) if error.kind() == OidcErrorKind::Unreachable => UNREACHABLE_MESSAGE,
            _ => NOT_SET_UP_MESSAGE,
        };
        ApiError::new(ErrorCode::Unavailable, message)
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_oidc::{Resource, TokenRefusal};

    use super::*;

    #[test]
    fn the_client_is_told_to_wait_or_to_ask_and_never_why() {
        let down = ProviderFailure::Oidc(OidcError::Paused(Resource::Document)).shown();
        assert_eq!(down.code, ErrorCode::Unavailable);
        assert_eq!(down.message, UNREACHABLE_MESSAGE);
        for failure in [
            ProviderFailure::NoPublicUrl,
            ProviderFailure::NoSecretsFolder,
            ProviderFailure::NotOpenIdConnect,
            ProviderFailure::Secret(SecretError::BadName),
            ProviderFailure::Oidc(OidcError::ClientRefused),
        ] {
            let shown = failure.shown();
            assert_eq!(shown.code, ErrorCode::Unavailable);
            assert_eq!(shown.message, NOT_SET_UP_MESSAGE, "{failure:?}");
        }
    }

    #[test]
    fn only_a_refused_code_or_token_is_a_refusal() {
        assert!(ProviderFailure::Oidc(OidcError::CodeRefused).is_refusal());
        assert!(ProviderFailure::Oidc(OidcError::Token(TokenRefusal::Expired)).is_refusal());
        assert!(!ProviderFailure::Oidc(OidcError::ClientRefused).is_refusal());
        assert!(!ProviderFailure::NoPublicUrl.is_refusal());
    }
}
