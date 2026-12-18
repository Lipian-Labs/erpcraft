// SPDX-License-Identifier: AGPL-3.0-only
//! What the two-factor methods take and give. Those that hold a code, a secret, a token or the
//! key show none of it in `Debug`.

use std::fmt;
use std::net::IpAddr;

use zeroize::Zeroizing;

use super::key::TwoFactorKey;
use super::proof::SetupProof;
use crate::directory::VerifiedDirectoryAccount;
use crate::ids::Principal;
use crate::password::Password;

/// The issuer an authenticator app shows the entry under.
const ISSUER: &str = "ERPCraft";

/// The second factor sent with a sign-in, with a password ([`crate::SignIn`]) or through the
/// tenant's directory ([`crate::AuthService::finish_directory_sign_in`]).
#[derive(Clone, Copy, Default)]
pub struct SecondFactor<'input> {
    /// The code typed: six digits from the authenticator app, or a recovery code. `None` when the
    /// client sent none, which a user whose factor is on is refused for with
    /// [`crate::AuthError::SecondFactorRequired`].
    pub code: Option<&'input str>,
    /// The server's key, `None` when it has none or could not read it: a code from the app is then
    /// refused as [`crate::AuthError::SecondFactorUnavailable`]; a recovery code still works.
    pub key: Option<&'input TwoFactorKey>,
}

impl SecondFactor<'_> {
    /// No code and no key: what a user without the factor needs.
    pub const NONE: Self = Self { code: None, key: None };
}

/// A user's two-factor sign-in as they may see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwoFactorStatus {
    /// Confirmed and in force. A set-up never confirmed is not on.
    pub is_on: bool,
    /// Recovery codes not used yet; 0 when it is off.
    pub recovery_codes_left: u32,
    /// Whether the server's key can check the user's codes: it has one, and for a factor that is
    /// on, the one it was set up under.
    pub is_available: bool,
    /// Whether the tenant's rule requires the user's factor ([`crate::TwoFactorRule`]): while it
    /// is off they may do nothing else, and once on they cannot turn it off.
    pub is_required: bool,
    /// Which password a set-up begun now would need ([`crate::SetupProof`]), by the rule the
    /// set-up itself goes by, read in the status's own transaction.
    pub setup_proof: SetupProof,
}

/// A set-up just begun: what the user gives their authenticator app, shown once, and the set-up's
/// id. `Debug` shows nothing; the secret is wiped from memory when dropped.
pub struct TwoFactorSetup {
    secret: Zeroizing<String>,
    otpauth_uri: Zeroizing<String>,
    setup_id: String,
}

impl TwoFactorSetup {
    /// The set-up `setup_id` of `secret_base32` for the user with `email`.
    pub(crate) fn new(secret_base32: Zeroizing<String>, email: &str, setup_id: String) -> Self {
        let otpauth_uri = Zeroizing::new(otpauth_uri(&secret_base32, email));
        Self { secret: secret_base32, otpauth_uri, setup_id }
    }

    /// The set-up's id: a random UUID the server made, which a confirm names
    /// ([`crate::AuthService::confirm_two_factor`]) so it finishes this set-up and no newer one.
    /// Not a secret, and it proves nothing by itself.
    #[must_use]
    pub fn setup_id(&self) -> &str {
        &self.setup_id
    }

    /// The secret in base32, for typing into an app by hand.
    #[must_use]
    pub fn secret_base32(&self) -> &str {
        &self.secret
    }

    /// The `otpauth://totp/...` URI, for a QR code.
    #[must_use]
    pub fn otpauth_uri(&self) -> &str {
        &self.otpauth_uri
    }
}

/// What beginning a set-up takes.
pub struct BeginTwoFactor<'a> {
    /// The signed-in user.
    pub principal: Principal,
    /// The access token the request came with; checked again inside the transaction.
    pub access_token: &'a str,
    /// The user's current ERPCraft password: required when they have one the tenant takes
    /// ([`crate::SetupProof::Password`]), ignored otherwise.
    pub current_password: Option<Password>,
    /// The proof that they typed their directory password: required when they sign in through the
    /// directory instead ([`crate::SetupProof::Directory`]), ignored otherwise.
    pub directory_account: Option<VerifiedDirectoryAccount>,
    /// The client's address, for the limits and the record of a wrong password.
    pub client_address: IpAddr,
    /// The server's key the secret is derived from.
    pub key: &'a TwoFactorKey,
}

/// What a step that needs a valid code takes: confirming a set-up, new recovery codes, turning it
/// off.
#[derive(Clone, Copy)]
pub struct UseTwoFactor<'a> {
    /// The signed-in user.
    pub principal: Principal,
    /// The access token the request came with: the session that stays when the others end;
    /// checked again inside the transaction.
    pub access_token: &'a str,
    /// The code typed: six digits, or (but to confirm) a recovery code.
    pub code: &'a str,
    /// The client's address, for the limits and the record of a wrong code.
    pub client_address: IpAddr,
    /// The server's key, `None` when it has none.
    pub key: Option<&'a TwoFactorKey>,
}

/// How the second factor of a session was given: the `user_sessions.second_factor` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionFactor {
    /// A code from the authenticator app.
    Totp,
    /// A recovery code.
    RecoveryCode,
}

impl SessionFactor {
    /// The column's value.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Totp => "totp",
            Self::RecoveryCode => "recovery_code",
        }
    }
}

/// The `otpauth` URI of `secret` for `email`: the label `ERPCraft:<email>` and the issuer
/// `ERPCraft`, percent-encoded, and the algorithm, digits and period spelt out.
fn otpauth_uri(secret: &str, email: &str) -> String {
    let issuer = percent_encoded(ISSUER);
    let account = percent_encoded(email);
    format!(
        "otpauth://totp/{issuer}:{account}?secret={secret}&issuer={issuer}&algorithm=SHA1\
         &digits=6&period=30"
    )
}

/// `text` with every byte but the unreserved ones (RFC 3986) written as `%XX`.
fn percent_encoded(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push_str(&hex::encode_upper([byte]));
        }
    }
    encoded
}

impl fmt::Debug for SecondFactor<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecondFactor")
            .field("has_code", &self.code.is_some())
            .field("has_key", &self.key.is_some())
            .finish()
    }
}

impl fmt::Debug for TwoFactorSetup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TwoFactorSetup(<redacted>)")
    }
}

impl fmt::Debug for BeginTwoFactor<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BeginTwoFactor")
            .field("principal", &self.principal)
            .field("has_current_password", &self.current_password.is_some())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for UseTwoFactor<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UseTwoFactor")
            .field("principal", &self.principal)
            .field("has_key", &self.key.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::ids::{TenantId, UserId};

    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const SETUP_ID: &str = "5f0c8a2e-3b1d-4c6e-9a7f-2d4b6c8e0a1f";

    #[test]
    fn the_uri_names_the_issuer_and_the_email_percent_encoded() {
        let secret = Zeroizing::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".to_owned());
        let setup = TwoFactorSetup::new(secret, "ana+erp@example.com", SETUP_ID.to_owned());
        assert_eq!(
            setup.otpauth_uri(),
            "otpauth://totp/ERPCraft:ana%2Berp%40example.com?\
             secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=ERPCraft&algorithm=SHA1&digits=6\
             &period=30"
        );
        assert_eq!(setup.secret_base32(), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(setup.setup_id(), SETUP_ID);
    }

    #[test]
    fn debug_shows_no_code_secret_token_or_password() {
        let key = TwoFactorKey::from_hex(KEY).unwrap();
        let principal = Principal { tenant_id: TenantId(1), user_id: UserId(2) };
        let factor = SecondFactor { code: Some("secret-code"), key: Some(&key) };
        let secret = Zeroizing::new("SECRETXX".to_owned());
        let setup = TwoFactorSetup::new(secret, "a@example.com", SETUP_ID.to_owned());
        let begin = BeginTwoFactor {
            principal,
            access_token: "secret-token",
            current_password: Some(Password::new("secret-password".to_owned())),
            directory_account: None,
            client_address: Ipv4Addr::LOCALHOST.into(),
            key: &key,
        };
        let using = UseTwoFactor {
            principal,
            access_token: "secret-token",
            code: "secret-code",
            client_address: Ipv4Addr::LOCALHOST.into(),
            key: Some(&key),
        };
        let shown = format!("{factor:?} {setup:?} {begin:?} {using:?}").to_lowercase();
        assert!(!shown.contains("secret"), "{shown}");
        assert!(!shown.contains("0001"), "{shown}");
        assert!(!shown.contains(SETUP_ID), "{shown}");
    }

    #[test]
    fn the_session_column_takes_two_words() {
        assert_eq!(SessionFactor::Totp.as_str(), "totp");
        assert_eq!(SessionFactor::RecoveryCode.as_str(), "recovery_code");
    }
}
