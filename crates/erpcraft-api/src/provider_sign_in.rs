// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's OpenID Connect provider (#102): the routes' bodies and
//! what client and server must agree on.
//!
//! The client makes a code verifier and a state, listens on 127.0.0.1 and sends
//! [`StartProviderSignIn`] to [`PROVIDER_START_PATH`]. It opens the URL of the answer in the
//! system browser. The provider sends the browser to the server ([`PROVIDER_CALLBACK_PATH`]), and
//! the server sends it on to the client, at [`LOOPBACK_PATH`] on the client's port, with the
//! client's `state` and either a one-time `code` or an `error` ([`ProviderSignInError`]). The
//! client exchanges the code and its verifier at [`PROVIDER_FINISH_PATH`] for a
//! [`crate::SessionResponse`].
//!
//! The verifier, the state and the challenge are each 43 characters of base64url (RFC 4648,
//! section 5, without padding), which is 32 bytes. The challenge is the SHA-256 of the verifier's
//! text (`S256`, RFC 7636).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::directory_sign_in::SignInProviderKind;

/// Which ways a tenant signs in: `POST` with [`SignInMethodsRequest`], answered with
/// [`SignInMethods`].
pub const SIGN_IN_METHODS_PATH: &str = "/api/v1/auth/methods";

/// Starts a sign-in through the provider: `POST` with [`StartProviderSignIn`], answered with
/// [`ProviderSignInStarted`].
pub const PROVIDER_START_PATH: &str = "/api/v1/auth/provider/start";

/// Where the provider sends the browser back to; no client calls it.
pub const PROVIDER_CALLBACK_PATH: &str = "/api/v1/auth/provider/callback";

/// Ends a sign-in through the provider: `POST` with [`FinishProviderSignIn`], answered with
/// [`crate::SessionResponse`].
pub const PROVIDER_FINISH_PATH: &str = "/api/v1/auth/provider/finish";

/// The path on the client's own listener the server sends the browser to:
/// `http://127.0.0.1:<port>/signed-in?state=<client state>&code=<code>`, or with
/// `error=<word>` instead of the code.
pub const LOOPBACK_PATH: &str = "/signed-in";

/// How many random bytes a code verifier and a client state are made from.
pub const CLIENT_SECRET_BYTES: usize = 32;

/// The length of a verifier, a state and a challenge: 32 bytes in base64url without padding.
const CLIENT_SECRET_CHARS: usize = 43;

/// The base64url alphabet, each character at its value.
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// What a client sends to learn how a tenant signs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInMethodsRequest {
    /// The tenant's name, as typed. One that does not exist is answered as a tenant with a
    /// password and no provider.
    pub tenant: String,
}

/// How a tenant signs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInMethods {
    /// Whether everybody may sign in with a password; `false` when only the tenant's local
    /// administrators may.
    pub password: bool,
    /// The tenant's provider, if it has one.
    pub provider: Option<SignInProvider>,
}

/// A provider, as the sign-in form shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInProvider {
    /// What people call it: the form offers "Sign in with <label>".
    pub label: String,
    /// How it is used: in the browser, or with a directory name and password typed into the
    /// form. An answer without it (a server from before directories) is a browser provider.
    #[serde(default)]
    pub kind: SignInProviderKind,
}

/// What a client sends to start a sign-in through the tenant's provider.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartProviderSignIn {
    /// The tenant's name.
    pub tenant: String,
    /// The port of 127.0.0.1 the client listens on.
    pub port: u16,
    /// The client's random state ([`is_client_state`]), which comes back with the browser.
    pub state: String,
    /// The [`code_challenge`] of the client's verifier.
    pub code_challenge: String,
}

/// A sign-in through the provider that has started.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSignInStarted {
    /// The page at the provider to open in the system browser.
    pub authorization_url: String,
    /// When the sign-in is given up, in ISO 8601, UTC.
    pub expires_at: String,
}

/// What a client sends to exchange its one-time code for a session.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishProviderSignIn {
    /// The tenant's name.
    pub tenant: String,
    /// The one-time code the browser brought to the client's listener.
    pub code: String,
    /// The verifier whose challenge started the sign-in.
    pub code_verifier: String,
}

// The three hold secrets, so `Debug` names the type and nothing in it.
crate::session::redacted_debug!(StartProviderSignIn, ProviderSignInStarted, FinishProviderSignIn);

/// Why the server sent the browser back without a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSignInError {
    /// The provider, or the user there, said no.
    Refused,
    /// No ERPCraft user goes with the account at the provider.
    NotLinked,
    /// The sign-in took too long.
    Expired,
    /// The provider could not be reached or did not answer as it should.
    Unavailable,
}

impl ProviderSignInError {
    /// Every word.
    pub const ALL: [Self; 4] = [Self::Refused, Self::NotLinked, Self::Expired, Self::Unavailable];

    /// The word in the `error` parameter, as serde writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::NotLinked => "not_linked",
            Self::Expired => "expired",
            Self::Unavailable => "unavailable",
        }
    }

    /// The error `word` names, if it is one of them.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|error| error.as_str() == word)
    }
}

/// `bytes`, fresh from the operating system's random source, as a code verifier or a client
/// state: 43 characters of base64url.
#[must_use]
pub fn client_secret(bytes: &[u8; CLIENT_SECRET_BYTES]) -> String {
    base64url(bytes)
}

/// The `S256` challenge of `verifier`: the base64url, without padding, of its SHA-256.
#[must_use]
pub fn code_challenge(verifier: &str) -> String {
    let digest: [u8; 32] = Sha256::digest(verifier.as_bytes()).into();
    base64url(&digest)
}

/// Whether `text` has the shape of a code challenge.
#[must_use]
pub fn is_code_challenge(text: &str) -> bool {
    is_base64url_of_32_bytes(text)
}

/// Whether `text` has the shape of a client state.
#[must_use]
pub fn is_client_state(text: &str) -> bool {
    is_base64url_of_32_bytes(text)
}

/// Whether `text` has the shape of a client's code verifier.
#[must_use]
pub fn is_code_verifier(text: &str) -> bool {
    is_base64url_of_32_bytes(text)
}

fn is_base64url_of_32_bytes(text: &str) -> bool {
    text.len() == CLIENT_SECRET_CHARS && text.bytes().all(|byte| ALPHABET.contains(&byte))
}

/// `bytes` in base64url without padding: each three bytes are four digits of six bits, and one or
/// two left over are two or three.
fn base64url(bytes: &[u8]) -> String {
    const SHIFTS: [u32; 4] = [18, 12, 6, 0];
    let mut text = String::with_capacity(CLIENT_SECRET_CHARS);
    for group in bytes.chunks(3) {
        let byte = |at: usize| group.get(at).copied().unwrap_or(0);
        let bits = u32::from_be_bytes([0, byte(0), byte(1), byte(2)]);
        let digits = group.len().saturating_add(1);
        for shift in SHIFTS.into_iter().take(digits) {
            text.push(digit(bits.checked_shr(shift).unwrap_or(0) & 0x3f));
        }
    }
    text
}

/// The digit for a value below 64.
fn digit(value: u32) -> char {
    let at = usize::try_from(value).unwrap_or(0);
    ALPHABET.get(at).copied().map_or('A', char::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 7636, appendix B.
    const RFC_BYTES: [u8; 32] = [
        116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212, 37,
        77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
    ];
    const RFC_VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    const RFC_CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

    #[test]
    fn the_rfcs_example_gives_its_verifier_and_challenge() {
        assert_eq!(client_secret(&RFC_BYTES), RFC_VERIFIER);
        assert_eq!(code_challenge(RFC_VERIFIER), RFC_CHALLENGE);
    }

    #[test]
    fn base64url_writes_what_is_left_over_without_padding() {
        // RFC 4648, section 10, without the padding.
        for (bytes, text) in
            [("", ""), ("f", "Zg"), ("fo", "Zm8"), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(base64url(bytes.as_bytes()), text);
        }
        // 0xfb 0xff is 111110 111111 1111(00): the two characters base64 writes as + and /.
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn a_state_or_challenge_is_43_characters_of_base64url() {
        assert!(is_code_challenge(RFC_CHALLENGE) && is_client_state(RFC_VERIFIER));
        assert!(is_code_verifier(RFC_VERIFIER));
        let short = "a".repeat(42);
        let long = "a".repeat(44);
        let padded = format!("{short}=");
        let plus = format!("{short}+");
        // 43 bytes, but the last two are one character.
        let accented = format!("{}é", "a".repeat(41));
        for refused in ["", &short, &long, &padded, &plus, &accented] {
            assert!(!is_code_challenge(refused) && !is_client_state(refused), "{refused:?}");
        }
    }

    #[test]
    fn each_error_word_reads_back_and_is_what_serde_writes() {
        for error in ProviderSignInError::ALL {
            assert_eq!(ProviderSignInError::from_word(error.as_str()), Some(error));
            let written = serde_json::to_string(&error).unwrap();
            assert_eq!(written, format!("\"{}\"", error.as_str()));
        }
        assert_eq!(ProviderSignInError::NotLinked.as_str(), "not_linked");
        assert_eq!(ProviderSignInError::from_word("Refused"), None);
    }

    #[test]
    fn a_provider_without_a_kind_is_a_browser_provider() {
        let old: SignInMethods =
            serde_json::from_str(r#"{"password":true,"provider":{"label":"Contoso"}}"#).unwrap();
        let provider = old.provider.unwrap();
        assert_eq!(provider.label, "Contoso");
        assert_eq!(provider.kind, SignInProviderKind::Browser);
        let label = "Contoso".to_owned();
        let directory = SignInProvider { label, kind: SignInProviderKind::Directory };
        let written = serde_json::to_string(&directory).unwrap();
        assert_eq!(written, r#"{"label":"Contoso","kind":"directory"}"#);
        assert_eq!(serde_json::from_str::<SignInProvider>(&written).unwrap(), directory);
    }

    #[test]
    fn debug_shows_no_secret() {
        let start = StartProviderSignIn {
            tenant: "acme".to_owned(),
            port: 49152,
            state: "secret-state".to_owned(),
            code_challenge: "secret-challenge".to_owned(),
        };
        let started = ProviderSignInStarted {
            authorization_url: "https://login.example/?state=secret".to_owned(),
            expires_at: "2026-01-15T09:30:00Z".to_owned(),
        };
        let finish = FinishProviderSignIn {
            tenant: "acme".to_owned(),
            code: "secret-code".to_owned(),
            code_verifier: "secret-verifier".to_owned(),
        };
        let shown = format!("{start:?} {started:?} {finish:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }
}
