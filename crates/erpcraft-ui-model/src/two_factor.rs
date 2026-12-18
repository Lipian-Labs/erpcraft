// SPDX-License-Identifier: AGPL-3.0-only
//! The values the two-factor screen sends and is given: a code, what proves who sets the factor
//! up, the secret for the authenticator app (with its set-up's id), the code that confirms that
//! set-up, and the recovery codes. Each holds a secret, so none has a serde form and the `Debug`
//! of each shows nothing of it.

/// A code from the authenticator app or a recovery code, as typed and without white space at
/// either end. Its shape is the server's to judge. `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct OneTimeCode(pub String);

/// What proves who is setting the factor up: the password the person signs in with, and for a
/// directory sign-in the directory user name. `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct SetUpProof {
    /// The directory user name, for a person who signed in through a directory; `None` otherwise.
    pub user_name: Option<String>,
    /// The password the person signs in with; `None` for a person who signed in through the
    /// browser.
    pub current_password: Option<String>,
}

/// The secret for the authenticator app, shown while the set-up waits for the app's first code.
/// `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct TwoFactorSecret {
    /// The shared secret in base32, for typing into the app by hand.
    pub secret: String,
    /// The same secret as an `otpauth://totp/` address, for a QR code.
    pub otpauth_uri: String,
    /// The set-up's id, which the confirm sends back so it finishes this set-up and no newer one;
    /// `None` from a server that sends none.
    pub setup_id: Option<String>,
}

/// The app's first code, and the id of the set-up it confirms (`None` when the server gave none,
/// and then none is sent). `Debug` shows nothing of either.
#[derive(Clone, PartialEq, Eq)]
pub struct TwoFactorConfirm {
    /// The code as typed.
    pub code: OneTimeCode,
    /// The id of the set-up the screen shows ([`TwoFactorSecret::setup_id`]).
    pub setup_id: Option<String>,
}

/// The recovery codes, shown once: each works once, in place of a code from the app. `Debug`
/// shows nothing of them.
#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryCodeList(pub Vec<String>);

impl std::fmt::Debug for OneTimeCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("OneTimeCode(..)")
    }
}

impl std::fmt::Debug for SetUpProof {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SetUpProof(..)")
    }
}

impl std::fmt::Debug for TwoFactorSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TwoFactorSecret(..)")
    }
}

impl std::fmt::Debug for TwoFactorConfirm {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TwoFactorConfirm(..)")
    }
}

impl std::fmt::Debug for RecoveryCodeList {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RecoveryCodeList(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_nothing_of_any_of_them() {
        let shown = [
            format!("{:?}", OneTimeCode("secret-0".to_owned())),
            format!(
                "{:?}",
                SetUpProof {
                    user_name: Some("secret-1".to_owned()),
                    current_password: Some("secret-2".to_owned()),
                }
            ),
            format!(
                "{:?}",
                TwoFactorSecret {
                    secret: "secret-3".to_owned(),
                    otpauth_uri: "otpauth://totp/secret-4".to_owned(),
                    setup_id: Some("secret-6".to_owned()),
                }
            ),
            format!("{:?}", RecoveryCodeList(vec!["secret-5".to_owned()])),
            format!(
                "{:?}",
                TwoFactorConfirm {
                    code: OneTimeCode("secret-7".to_owned()),
                    setup_id: Some("secret-8".to_owned()),
                }
            ),
        ];
        for text in shown {
            assert!(!text.contains("secret-"), "{text}");
        }
    }
}
