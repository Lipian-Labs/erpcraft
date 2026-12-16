// SPDX-License-Identifier: AGPL-3.0-only
//! [`DirectoryFailure`]: what goes wrong between this server and a tenant's directory, told apart
//! for the log, and what a client is shown of it. A refusal of the person is not one: it reads as
//! a wrong password (`AuthError::InvalidCredentials`).
//!
//! No text here holds the name typed, a password, a person's DN or a directory id: the
//! directory's own errors hold none (erpcraft-directory), and the secrets' name only theirs.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_directory::DirectoryError;
use erpcraft_secrets::SecretError;
use thiserror::Error;

/// What the client sees while the directory is out of reach, or this server is busy with it.
const UNREACHABLE_MESSAGE: &str =
    "Your organisation's directory can't be reached right now. Try again in a moment.";

/// What the client sees when an administrator must act; the log says on what.
const NOT_SET_UP_MESSAGE: &str = "Signing in through your organisation's directory is not set \
     up correctly on this server. Tell your administrator.";

/// Why the directory could not be asked.
#[derive(Debug, Error)]
pub(crate) enum DirectoryFailure {
    /// This server already asks directories as many things at once as it may.
    #[error("too many directory requests at once on this server")]
    Busy,
    /// The server has no folder of secrets.
    #[error("a tenant has a sign-in directory, but ERPCRAFT_SECRETS_DIR is not set")]
    NoSecretsFolder,
    /// The service account's password could not be read.
    #[error("the directory's service account password could not be read")]
    Secret(#[source] SecretError),
    /// The directory's CA certificates could not be read.
    #[error("the directory's CA certificates could not be read")]
    Certificates(#[source] SecretError),
    /// The settings name a kind or a security this server's directory client does not know;
    /// both crates keep the same words, so only a mismatch of versions gets here.
    #[error("the directory's kind or security is not one this server knows")]
    UnknownWord,
    /// No server of the directory answered, or it is set up wrongly.
    #[error("the directory could not be asked")]
    Directory(#[source] DirectoryError),
    /// The tenant's provider could not be read.
    #[error("the tenant's sign-in provider could not be read")]
    Settings(#[source] erpcraft_auth::AuthError),
    /// The tenant's directory was changed or removed since the session was looked up.
    #[error("the tenant's directory was changed since the session was looked up")]
    Changed,
    /// The task that asked the directory did not finish.
    #[error("the directory sign-in was interrupted")]
    Interrupted(#[source] tokio::task::JoinError),
}

impl DirectoryFailure {
    /// What the client sees: `UNAVAILABLE` either way, with what to do.
    pub(crate) fn shown(&self) -> ApiError {
        let message = match self {
            Self::Busy
            | Self::Directory(DirectoryError::Unavailable(_))
            | Self::Settings(_)
            | Self::Interrupted(_) => UNREACHABLE_MESSAGE,
            _ => NOT_SET_UP_MESSAGE,
        };
        ApiError::new(ErrorCode::Unavailable, message)
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_directory::Failures;

    use super::*;

    #[tokio::test]
    async fn the_client_is_told_to_wait_or_to_ask_and_never_why() {
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        let interrupted = task.await.unwrap_err();
        for failure in [
            DirectoryFailure::Busy,
            DirectoryFailure::Interrupted(interrupted),
            DirectoryFailure::Settings(erpcraft_auth::AuthError::DirectoryUnavailable),
            DirectoryFailure::Directory(DirectoryError::Unavailable(Failures::default())),
        ] {
            let shown = failure.shown();
            assert_eq!(shown.code, ErrorCode::Unavailable);
            assert_eq!(shown.message, UNREACHABLE_MESSAGE, "{failure:?}");
        }
        for failure in [
            DirectoryFailure::NoSecretsFolder,
            DirectoryFailure::Secret(SecretError::BadName),
            DirectoryFailure::Certificates(SecretError::BadName),
            DirectoryFailure::UnknownWord,
            DirectoryFailure::Directory(DirectoryError::Misconfigured(Failures::default())),
        ] {
            let shown = failure.shown();
            assert_eq!(shown.code, ErrorCode::Unavailable);
            assert_eq!(shown.message, NOT_SET_UP_MESSAGE, "{failure:?}");
        }
    }
}
