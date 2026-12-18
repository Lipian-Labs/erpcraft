// SPDX-License-Identifier: AGPL-3.0-only
//! Two-factor sign-in (#23): a person turns it on with an authenticator app (TOTP, RFC 6238), and
//! from then on a password, or a directory password, starts no session without a code from the
//! app or one of their recovery codes. The code travels in the sign-in request itself
//! ([`crate::SignInRequest::code`], [`crate::DirectorySignInRequest::code`]): a sign-in without one
//! for a person who has the factor on is refused as [`crate::ErrorCode::SecondFactorRequired`], and
//! the client asks for the code and sends the whole request again with it.
//!
//! The routes below take a signed-in person's access token only (never an API key or an agent
//! key) and no idempotency key, as sign-in takes none:
//!
//! | Route | Body | Answer |
//! |---|---|---|
//! | `GET` [`TWO_FACTOR_PATH`] | | 200 [`TwoFactorStatus`] |
//! | `POST` [`TWO_FACTOR_SETUP_PATH`] | [`TwoFactorSetupRequest`] | 200 [`TwoFactorSetup`] |
//! | `POST` [`TWO_FACTOR_CONFIRM_PATH`] | [`TwoFactorCodeRequest`] | 200 [`RecoveryCodes`] |
//! | `POST` [`TWO_FACTOR_RECOVERY_CODES_PATH`] | [`TwoFactorCodeRequest`] | 200 [`RecoveryCodes`] |
//! | `POST` [`TWO_FACTOR_DISABLE_PATH`] | [`TwoFactorCodeRequest`] | 204 |
//!
//! Setting up gives the secret to put in the app; confirming with the app's first code turns the
//! factor on, ends the person's other sessions and gives the recovery codes. New recovery codes
//! and turning the factor off each need a code from the app or a recovery code. The bodies that
//! hold a secret, a code or a password show nothing of it in `Debug`.

use serde::{Deserialize, Serialize};

/// The person's two-factor state: `GET`, answered with [`TwoFactorStatus`].
pub const TWO_FACTOR_PATH: &str = "/api/v1/two-factor";

/// Starts setting the factor up: `POST` with [`TwoFactorSetupRequest`], answered with
/// [`TwoFactorSetup`]. A set-up never confirmed is replaced by the next one.
pub const TWO_FACTOR_SETUP_PATH: &str = "/api/v1/two-factor/setup";

/// Turns the factor on with the app's first code: `POST` with [`TwoFactorCodeRequest`], answered
/// with [`RecoveryCodes`].
pub const TWO_FACTOR_CONFIRM_PATH: &str = "/api/v1/two-factor/confirm";

/// Replaces the recovery codes: `POST` with [`TwoFactorCodeRequest`], answered with
/// [`RecoveryCodes`]; the old ones stop working.
pub const TWO_FACTOR_RECOVERY_CODES_PATH: &str = "/api/v1/two-factor/recovery-codes";

/// Turns the factor off: `POST` with [`TwoFactorCodeRequest`], answered `204`.
pub const TWO_FACTOR_DISABLE_PATH: &str = "/api/v1/two-factor/disable";

/// Whether the person has two-factor sign-in on, and whether this server can set it up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwoFactorStatus {
    /// Whether the factor is on: a password alone no longer starts a session.
    pub is_on: bool,
    /// How many recovery codes are still unused; 0 while the factor is off.
    pub recovery_codes_left: u32,
    /// Whether this server can check the person's codes from an app, or set a factor up: it has its
    /// two-factor key and, for a factor that is on, the one it was set up with. Recovery codes work
    /// either way.
    pub is_available: bool,
    /// Whether the person's organisation requires their factor: while it is off they may do
    /// nothing but turn it on, and once on they cannot turn it off. Read as `false` from a server
    /// that does not send it.
    #[serde(default)]
    pub is_required: bool,
}

/// What a person sends to start setting the factor up.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorSetupRequest {
    /// The name the person signs in to their organisation's directory with: required, with the
    /// password there as `current_password`, when they sign in through a directory and not with an
    /// ERPCraft password; ignored otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    /// The password the person signs in with, ERPCraft's own or their directory's. Left out only
    /// by a person who signs in through an OpenID Connect provider and has none here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_password: Option<String>,
}

/// The secret to put in the authenticator app, shown once.
#[derive(Clone, Serialize, Deserialize)]
pub struct TwoFactorSetup {
    /// The shared secret in base32 (RFC 4648, no padding), for typing into the app by hand.
    pub secret: String,
    /// The same secret as an `otpauth://totp/` address, for a QR code.
    pub otpauth_uri: String,
}

/// A code from the authenticator app (six digits) or a recovery code
/// (`XXXX-XXXX-XXXX-XXXX`, with or without the hyphens, in any case).
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorCodeRequest {
    /// The code as typed.
    pub code: String,
}

/// The person's recovery codes, shown once: each works once, in place of a code from the app.
#[derive(Clone, Serialize, Deserialize)]
pub struct RecoveryCodes {
    /// Ten codes, each written `XXXX-XXXX-XXXX-XXXX`.
    pub recovery_codes: Vec<String>,
}

// Each holds a secret, a code or a password.
crate::session::redacted_debug!(
    TwoFactorSetupRequest,
    TwoFactorSetup,
    TwoFactorCodeRequest,
    RecoveryCodes
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_no_secret() {
        let shown = [
            format!(
                "{:?}",
                TwoFactorSetupRequest {
                    user_name: Some("secret-0".to_owned()),
                    current_password: Some("secret-1".to_owned()),
                }
            ),
            format!(
                "{:?}",
                TwoFactorSetup {
                    secret: "secret-2".to_owned(),
                    otpauth_uri: "otpauth://totp/secret-3".to_owned(),
                }
            ),
            format!("{:?}", TwoFactorCodeRequest { code: "secret-4".to_owned() }),
            format!("{:?}", RecoveryCodes { recovery_codes: vec!["secret-5".to_owned()] }),
        ];
        for text in shown {
            assert!(!text.contains("secret"), "{text}");
        }
    }

    #[test]
    fn a_set_up_without_a_password_is_an_empty_object() {
        let request: TwoFactorSetupRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(request.current_password, None);
        assert_eq!(serde_json::to_string(&request).unwrap(), "{}");
        let body = r#"{"current_password":"p"}"#;
        let request: TwoFactorSetupRequest = serde_json::from_str(body).unwrap();
        assert_eq!(request.current_password.as_deref(), Some("p"));
        assert_eq!(request.user_name, None);
        let body = r#"{"user_name":"ana","current_password":"p"}"#;
        let request: TwoFactorSetupRequest = serde_json::from_str(body).unwrap();
        assert_eq!(request.user_name.as_deref(), Some("ana"));
        assert_eq!(serde_json::to_string(&request).unwrap(), body);
    }

    #[test]
    fn unknown_fields_are_refused() {
        assert!(serde_json::from_str::<TwoFactorSetupRequest>(r#"{"password":"p"}"#).is_err());
        let body = r#"{"code":"123456","remember":true}"#;
        assert!(serde_json::from_str::<TwoFactorCodeRequest>(body).is_err());
        assert!(serde_json::from_str::<TwoFactorCodeRequest>("{}").is_err());
    }

    #[test]
    fn the_status_reads_back() {
        let status = TwoFactorStatus {
            is_on: true,
            recovery_codes_left: 9,
            is_available: false,
            is_required: true,
        };
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(
            json,
            r#"{"is_on":true,"recovery_codes_left":9,"is_available":false,"is_required":true}"#
        );
        assert_eq!(serde_json::from_str::<TwoFactorStatus>(&json).unwrap(), status);
    }

    #[test]
    fn a_status_from_an_older_server_is_not_required() {
        let older = r#"{"is_on":false,"recovery_codes_left":0,"is_available":true}"#;
        let status: TwoFactorStatus = serde_json::from_str(older).unwrap();
        assert!(!status.is_required);
    }

    #[test]
    fn the_paths_are_under_two_factor() {
        for path in [
            TWO_FACTOR_SETUP_PATH,
            TWO_FACTOR_CONFIRM_PATH,
            TWO_FACTOR_RECOVERY_CODES_PATH,
            TWO_FACTOR_DISABLE_PATH,
        ] {
            assert!(path.starts_with(&format!("{TWO_FACTOR_PATH}/")), "{path}");
        }
    }
}
