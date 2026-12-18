// SPDX-License-Identifier: AGPL-3.0-only
//! [`TwoFactorRefusal`]: what this server refuses about two-factor sign-in on its own, before or
//! after erpcraft-auth: a credential that is not a person's session, a key it does not have, and
//! a person whose organisation requires the factor asking for anything else before turning it on
//! (`crate::auth::setup_gate`).
//! erpcraft-auth's own refusals (a wrong code, already on, not on) are mapped with its other
//! errors in `crate::respond`.
//!
//! No text here holds a code, a secret, the key or a path: the key's failures name only the
//! file's name (erpcraft-secrets).

use erpcraft_api::{ApiError, ErrorCode};
use thiserror::Error;

use super::key::KeyFailure;

/// What the client sees when an API key asks for a two-factor route.
const SESSION_ONLY_MESSAGE: &str = "Two-factor sign-in is set up by a signed-in person, not \
     with an API key. Sign in and send your access token.";

/// What the client sees when setting up needs a key the server does not have.
const NOT_SET_UP_MESSAGE: &str = "Two-factor sign-in is not set up on this server. Tell your \
     administrator.";

/// What the client sees when a code from an app can't be checked.
const CODE_UNCHECKED_MESSAGE: &str = "Codes from an authenticator app can't be checked on this \
     server right now. Use one of your recovery codes, or tell your administrator.";

/// What the client sees on every route but the two-factor ones while their organisation requires
/// the factor and theirs is off.
pub(crate) const SETUP_REQUIRED_MESSAGE: &str =
    "Your organisation requires two-factor sign-in. Turn it on to continue.";

/// Why a two-factor request was refused by this server.
#[derive(Debug, Error)]
pub(crate) enum TwoFactorRefusal {
    /// The bearer credential is an API key, not a signed-in person's access token.
    #[error("a two-factor route was asked with an API key")]
    SessionOnly,
    /// Setting up needs the key, and it could not be used.
    #[error("two-factor sign-in can't be set up without the server's key")]
    NotSetUp(#[source] KeyFailure),
    /// A code from an app came for a person with the factor on, and the key could not be used:
    /// refused, never let through on the password alone.
    #[error("a code from an authenticator app could not be checked")]
    CodeUnchecked(#[source] KeyFailure),
    /// The person's organisation requires two-factor sign-in, theirs is off, and the request is
    /// for something else than turning it on.
    #[error("the organisation requires two-factor sign-in and it is off")]
    SetupRequired,
}

impl TwoFactorRefusal {
    /// What the client sees: `FORBIDDEN` for an API key, `UNAVAILABLE` for a missing key,
    /// `SECOND_FACTOR_SETUP_REQUIRED` (403) for a factor the organisation requires.
    pub(crate) fn shown(&self) -> ApiError {
        match self {
            Self::SessionOnly => ApiError::new(ErrorCode::Forbidden, SESSION_ONLY_MESSAGE),
            Self::NotSetUp(_) => ApiError::new(ErrorCode::Unavailable, NOT_SET_UP_MESSAGE),
            Self::CodeUnchecked(_) => ApiError::new(ErrorCode::Unavailable, CODE_UNCHECKED_MESSAGE),
            Self::SetupRequired => {
                ApiError::new(ErrorCode::SecondFactorSetupRequired, SETUP_REQUIRED_MESSAGE)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_has_its_code_and_says_what_to_do() {
        let session = TwoFactorRefusal::SessionOnly.shown();
        assert_eq!((session.code, session.code.status()), (ErrorCode::Forbidden, 403));
        let setup = TwoFactorRefusal::NotSetUp(KeyFailure::NoSecretsFolder).shown();
        assert_eq!(
            (setup.code, setup.message.as_str()),
            (ErrorCode::Unavailable, NOT_SET_UP_MESSAGE)
        );
        let code = TwoFactorRefusal::CodeUnchecked(KeyFailure::Changed).shown();
        assert_eq!(code.code, ErrorCode::Unavailable);
        assert!(code.message.contains("recovery codes"), "{}", code.message);
        let required = TwoFactorRefusal::SetupRequired.shown();
        let expected = (ErrorCode::SecondFactorSetupRequired, 403, SETUP_REQUIRED_MESSAGE);
        assert_eq!((required.code, required.code.status(), required.message.as_str()), expected);
    }

    #[test]
    fn the_log_keeps_why_the_key_was_missing() {
        let refusal = TwoFactorRefusal::CodeUnchecked(KeyFailure::NoSecretsFolder);
        let source = std::error::Error::source(&refusal).map(ToString::to_string);
        assert_eq!(source, Some(KeyFailure::NoSecretsFolder.to_string()));
    }
}
