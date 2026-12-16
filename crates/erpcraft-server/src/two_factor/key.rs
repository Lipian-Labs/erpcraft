// SPDX-License-Identifier: AGPL-3.0-only
//! The server's two-factor key: the file [`KEY_NAME`] in the folder of secrets
//! (`ERPCRAFT_SECRETS_DIR`), 64 hex digits, from which erpcraft-auth derives each person's TOTP
//! secret. It is read through erpcraft-secrets each time it is needed, never kept between
//! requests, so a key put in place or replaced is used at once.
//!
//! [`load_key`] is for what cannot go on without the key (setting up, and the status's
//! `is_available`). [`CodeKey`] is for a request that carries a code: the key is looked for only
//! when a code came, so a sign-in without one reads no file, and whether a file is read never
//! depends on whether the person has a factor. A key that is missing or unreadable is then `None`
//! for erpcraft-auth, which refuses a code from the app (never the password alone) and still
//! takes a recovery code, which needs no key; why it was missing is kept for the log.

use erpcraft_auth::clock::Timestamp;
use erpcraft_auth::{AuthError, TwoFactorKey, TwoFactorKeyError};
use erpcraft_secrets::{SecretError, read_secret};
use thiserror::Error;

use super::refusal::TwoFactorRefusal;
use crate::config::SignInConfig;
use crate::respond::ServerError;

/// The name of the key's file in the folder of secrets.
pub(crate) const KEY_NAME: &str = "two-factor-key";

/// Why the two-factor key could not be used. No text holds the key or the folder's path.
#[derive(Debug, Error)]
pub(crate) enum KeyFailure {
    /// The server has no folder of secrets, so it has no key.
    #[error("ERPCRAFT_SECRETS_DIR is not set, so this server has no two-factor key")]
    NoSecretsFolder,
    /// The file could not be read, is empty or too long.
    #[error("the two-factor key could not be read")]
    Secret(#[source] SecretError),
    /// The file holds something other than 64 hex digits.
    #[error("the two-factor key is not 64 hex digits")]
    Malformed(#[source] TwoFactorKeyError),
    /// The key was read, but it is not the one the person's factor was set up with.
    #[error("the two-factor key is not the one the factor was set up with")]
    Changed,
}

/// The two-factor key, read now.
///
/// # Errors
/// [`KeyFailure`] when the server has no folder of secrets, or the file can't be read or is not
/// 64 hex digits.
pub(crate) async fn load_key(config: &SignInConfig) -> Result<TwoFactorKey, KeyFailure> {
    let folder = config.secrets_dir.as_deref().ok_or(KeyFailure::NoSecretsFolder)?;
    let text = read_secret(folder, KEY_NAME).await.map_err(KeyFailure::Secret)?;
    TwoFactorKey::from_hex(text.expose()).map_err(KeyFailure::Malformed)
}

/// The key for a request that may carry a code: read only when it does.
pub(crate) struct CodeKey {
    /// The key, when a code came and the key could be read.
    key: Option<TwoFactorKey>,
    /// Why it could not be, when a code came; kept for the log.
    failure: Option<KeyFailure>,
}

impl CodeKey {
    /// Reads the key if `code` is there; otherwise reads nothing.
    pub(crate) async fn read(config: &SignInConfig, code: Option<&str>) -> Self {
        if code.is_none() {
            return Self { key: None, failure: None };
        }
        match load_key(config).await {
            Ok(key) => Self { key: Some(key), failure: None },
            Err(failure) => Self { key: None, failure: Some(failure) },
        }
    }

    /// The key, for erpcraft-auth; `None` when no code came or it could not be read.
    pub(crate) fn key(&self) -> Option<&TwoFactorKey> {
        self.key.as_ref()
    }

    /// erpcraft-auth's `error` as the client is answered: a code that could not be checked names
    /// why the key was missing, or that it changed; anything else as the sign-in service's error.
    pub(crate) fn refusal(self, error: AuthError, now: Timestamp) -> ServerError {
        match error {
            AuthError::SecondFactorUnavailable => {
                let failure = self.failure.unwrap_or(KeyFailure::Changed);
                ServerError::TwoFactor(TwoFactorRefusal::CodeUnchecked(failure))
            }
            other => ServerError::from_auth(other, now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_code_reads_no_key_and_a_server_without_secrets_has_none() {
        let config = SignInConfig::default();
        let none = CodeKey::read(&config, None).await;
        assert!(none.key().is_none() && none.failure.is_none());
        let sent = CodeKey::read(&config, Some("123456")).await;
        assert!(sent.key().is_none());
        assert!(matches!(sent.failure, Some(KeyFailure::NoSecretsFolder)));
        assert!(matches!(load_key(&config).await, Err(KeyFailure::NoSecretsFolder)));
    }

    #[tokio::test]
    async fn a_code_unchecked_for_lack_of_a_key_says_why_and_a_read_key_says_it_changed() {
        let now = Timestamp::from_unix_micros(0);
        let sent = CodeKey::read(&SignInConfig::default(), Some("123456")).await;
        let refused = sent.refusal(AuthError::SecondFactorUnavailable, now);
        let missing = TwoFactorRefusal::CodeUnchecked(KeyFailure::NoSecretsFolder);
        assert!(
            matches!(refused, ServerError::TwoFactor(ref r) if same(r, &missing)),
            "{refused:?}"
        );
        let read = CodeKey { key: None, failure: None };
        let refused = read.refusal(AuthError::SecondFactorUnavailable, now);
        let changed = TwoFactorRefusal::CodeUnchecked(KeyFailure::Changed);
        assert!(
            matches!(refused, ServerError::TwoFactor(ref r) if same(r, &changed)),
            "{refused:?}"
        );
        let other = CodeKey { key: None, failure: None };
        let refused = other.refusal(AuthError::SecondFactorRefused, now);
        assert!(matches!(refused, ServerError::Auth(AuthError::SecondFactorRefused)));
    }

    /// Whether `a` and `b` are the same refusal for the same reason.
    fn same(a: &TwoFactorRefusal, b: &TwoFactorRefusal) -> bool {
        format!("{a:?}") == format!("{b:?}")
    }
}
