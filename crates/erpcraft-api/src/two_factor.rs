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
//! | `POST` [`TWO_FACTOR_CONFIRM_PATH`] | [`TwoFactorConfirmRequest`] | 200 [`RecoveryCodes`] |
//! | `POST` [`TWO_FACTOR_RECOVERY_CODES_PATH`] | [`TwoFactorCodeRequest`] | 200 [`RecoveryCodes`] |
//! | `POST` [`TWO_FACTOR_DISABLE_PATH`] | [`TwoFactorCodeRequest`] | 204 |
//!
//! The status says which password a set-up needs ([`TwoFactorStatus::setup_proof`]), so a client
//! asks for the right one from the start. Setting up gives the secret to put in the app and the
//! set-up's id; confirming with the app's first code, naming that id, turns the factor on, ends
//! the person's other sessions and gives the recovery codes. A confirm whose set-up was replaced
//! by a newer one, begun in another session of the person, is refused as `CONFLICT` with a detail
//! on [`SETUP_ID_FIELD`], and spends nothing. New recovery codes and turning the factor off each
//! need a code from the app or a recovery code. The bodies that hold a secret, a code, a password
//! or a set-up's id show nothing of it in `Debug`.
//!
//! An older server leaves `setup_proof` and `setup_id` out, and a client reads them as not said;
//! a client that has no id sends none, and the server then confirms whatever set-up is pending.

use serde::{Deserialize, Serialize};

/// The person's two-factor state: `GET`, answered with [`TwoFactorStatus`].
pub const TWO_FACTOR_PATH: &str = "/api/v1/two-factor";

/// Starts setting the factor up: `POST` with [`TwoFactorSetupRequest`], answered with
/// [`TwoFactorSetup`]. A set-up never confirmed is replaced by the next one.
pub const TWO_FACTOR_SETUP_PATH: &str = "/api/v1/two-factor/setup";

/// Turns the factor on with the app's first code: `POST` with [`TwoFactorConfirmRequest`],
/// answered with [`RecoveryCodes`].
pub const TWO_FACTOR_CONFIRM_PATH: &str = "/api/v1/two-factor/confirm";

/// The field a confirm refused for a replaced set-up names in its error's details: the request's
/// [`TwoFactorConfirmRequest::setup_id`]. A client tells that refusal from the other `CONFLICT`s
/// of a confirm (a set-up too old, a factor already on) by it.
pub const SETUP_ID_FIELD: &str = "setup_id";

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
    /// Which password a set-up begun now would need, by the rule the set-up itself goes by.
    /// `None` from a server that does not send it: the client then guesses from the way the
    /// person signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_proof: Option<TwoFactorSetupProof>,
}

/// Which password setting the factor up needs: the person's own ERPCraft password when they have
/// one their organisation still takes, else the password of the directory account they are linked
/// to, else none (they sign in only through an OpenID Connect provider).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TwoFactorSetupProof {
    /// The person's ERPCraft password, in [`TwoFactorSetupRequest::current_password`].
    Password,
    /// Their directory's password, with their name there
    /// ([`TwoFactorSetupRequest::user_name`]).
    Directory,
    /// No password: the set-up request is `{}`.
    #[serde(rename = "none")]
    Nothing,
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

/// The secret to put in the authenticator app, shown once, and the set-up's id.
#[derive(Clone, Serialize, Deserialize)]
pub struct TwoFactorSetup {
    /// The shared secret in base32 (RFC 4648, no padding), for typing into the app by hand.
    pub secret: String,
    /// The same secret as an `otpauth://totp/` address, for a QR code.
    pub otpauth_uri: String,
    /// The set-up's id, a UUID the server made, to send back with the confirm
    /// ([`TwoFactorConfirmRequest::setup_id`]). Not a secret, and it proves nothing by itself.
    /// `None` from a server that does not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_id: Option<String>,
}

/// A code from the authenticator app (six digits) or a recovery code
/// (`XXXX-XXXX-XXXX-XXXX`, with or without the hyphens, in any case).
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorCodeRequest {
    /// The code as typed.
    pub code: String,
}

/// The app's first code, confirming a set-up, and which set-up it confirms.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorConfirmRequest {
    /// The code as typed: six digits from the app.
    pub code: String,
    /// The id of the set-up the client showed ([`TwoFactorSetup::setup_id`]): when it is not the
    /// pending set-up's, the confirm is refused as `CONFLICT` and nothing is spent. Left out by a
    /// client that has none (an older one, or one given none by an older server): the pending
    /// set-up is confirmed, whichever session began it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_id: Option<String>,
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
    TwoFactorConfirmRequest,
    RecoveryCodes
);

#[cfg(test)]
mod tests {
    use super::*;

    /// A set-up's id, as a server writes one.
    const SETUP_ID: &str = "5f0c8a2e-3b1d-4c6e-9a7f-2d4b6c8e0a1f";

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
                    setup_id: Some("secret-6".to_owned()),
                }
            ),
            format!("{:?}", TwoFactorCodeRequest { code: "secret-4".to_owned() }),
            format!("{:?}", RecoveryCodes { recovery_codes: vec!["secret-5".to_owned()] }),
            format!(
                "{:?}",
                TwoFactorConfirmRequest {
                    code: "secret-7".to_owned(),
                    setup_id: Some("secret-8".to_owned()),
                }
            ),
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
            setup_proof: Some(TwoFactorSetupProof::Directory),
        };
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(
            json,
            r#"{"is_on":true,"recovery_codes_left":9,"is_available":false,"is_required":true,"setup_proof":"directory"}"#
        );
        assert_eq!(serde_json::from_str::<TwoFactorStatus>(&json).unwrap(), status);
    }

    #[test]
    fn a_status_from_an_older_server_is_not_required_and_names_no_proof() {
        let older = r#"{"is_on":false,"recovery_codes_left":0,"is_available":true}"#;
        let status: TwoFactorStatus = serde_json::from_str(older).unwrap();
        assert!(!status.is_required);
        assert_eq!(status.setup_proof, None);
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(
            json,
            r#"{"is_on":false,"recovery_codes_left":0,"is_available":true,"is_required":false}"#
        );
    }

    #[test]
    fn the_proofs_are_three_lower_case_words() {
        let proofs = [
            (TwoFactorSetupProof::Password, r#""password""#),
            (TwoFactorSetupProof::Directory, r#""directory""#),
            (TwoFactorSetupProof::Nothing, r#""none""#),
        ];
        for (proof, json) in proofs {
            assert_eq!(serde_json::to_string(&proof).unwrap(), json);
            assert_eq!(serde_json::from_str::<TwoFactorSetupProof>(json).unwrap(), proof);
        }
        assert!(serde_json::from_str::<TwoFactorSetupProof>(r#""nothing""#).is_err());
    }

    #[test]
    fn a_set_up_carries_its_id_and_reads_an_older_servers_without_one() {
        let setup = TwoFactorSetup {
            secret: "JBSWY3DPEHPK3PXP".to_owned(),
            otpauth_uri: "otpauth://totp/x".to_owned(),
            setup_id: Some(SETUP_ID.to_owned()),
        };
        let json = serde_json::to_string(&setup).unwrap();
        let expected = format!(
            r#"{{"secret":"JBSWY3DPEHPK3PXP","otpauth_uri":"otpauth://totp/x","setup_id":"{SETUP_ID}"}}"#
        );
        assert_eq!(json, expected);
        let older = r#"{"secret":"JBSWY3DPEHPK3PXP","otpauth_uri":"otpauth://totp/x"}"#;
        let read: TwoFactorSetup = serde_json::from_str(older).unwrap();
        assert_eq!(read.setup_id, None);
    }

    #[test]
    fn a_confirm_names_its_set_up_or_is_an_older_clients_code_alone() {
        let named = TwoFactorConfirmRequest {
            code: "123456".to_owned(),
            setup_id: Some(SETUP_ID.to_owned()),
        };
        let json = serde_json::to_string(&named).unwrap();
        assert_eq!(json, format!(r#"{{"code":"123456","setup_id":"{SETUP_ID}"}}"#));
        let read: TwoFactorConfirmRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(read.setup_id.as_deref(), Some(SETUP_ID));
        let unnamed = TwoFactorConfirmRequest { code: "123456".to_owned(), setup_id: None };
        let older = r#"{"code":"123456"}"#;
        assert_eq!(serde_json::to_string(&unnamed).unwrap(), older);
        let read: TwoFactorConfirmRequest = serde_json::from_str(older).unwrap();
        assert_eq!((read.code.as_str(), read.setup_id), ("123456", None));
        let body = r#"{"code":"123456","remember":true}"#;
        assert!(serde_json::from_str::<TwoFactorConfirmRequest>(body).is_err());
        // The other routes that take a code take no set-up.
        let body = format!(r#"{{"code":"123456","setup_id":"{SETUP_ID}"}}"#);
        assert!(serde_json::from_str::<TwoFactorCodeRequest>(&body).is_err());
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
