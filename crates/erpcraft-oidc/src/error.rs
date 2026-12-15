// SPDX-License-Identifier: AGPL-3.0-only
//! What can go wrong, told apart so a caller can say "the provider is unreachable" for one and
//! "this sign-in is refused" for another ([`OidcError::kind`]).
//!
//! No variant holds a token, a code, a secret, a nonce or a verifier, nor any text the provider
//! sent with an error. A failure to read the token endpoint's answer, or the id token, keeps no
//! source on purpose: serde's and base64's messages can repeat the value they refused.

use std::fmt;

use thiserror::Error;

/// What was being asked of the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    /// Its published document (`/.well-known/openid-configuration`).
    Document,
    /// Its published keys.
    Keys,
    /// The exchange of a code for an id token.
    Token,
}

impl fmt::Display for Resource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Document => "published document",
            Self::Keys => "published keys",
            Self::Token => "token endpoint",
        })
    }
}

/// The three things an [`OidcError`] can mean for the person signing in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OidcErrorKind {
    /// The provider did not answer, or answered that it can't right now: try again later.
    Unreachable,
    /// The provider or ERPCraft is set up wrongly: an administrator must act.
    Misconfigured,
    /// The provider answered and this sign-in is refused: the code or the token is no good.
    Refused,
}

/// Every failure of this crate.
#[derive(Debug, Error)]
pub enum OidcError {
    /// The HTTP client could not be built.
    #[error("the HTTP client could not be built")]
    HttpClient(#[source] reqwest::Error),
    /// Another signature back end was installed in this process before this crate's.
    #[error("another signature back end is already installed in this process")]
    SignaturesTaken,
    /// The configured issuer is not an address a provider can have.
    #[error("the issuer is not an https address without a query or a fragment")]
    InvalidIssuer,
    /// No answer: no connection, a time-out, or a connection cut off.
    #[error("the provider's {resource} could not be reached")]
    Unreachable {
        /// What was asked for.
        resource: Resource,
        /// Why, without the address.
        #[source]
        source: reqwest::Error,
    },
    /// The last try failed a few seconds ago, so the provider was not asked again.
    #[error("the provider's {0} could not be read a moment ago; it is asked again shortly")]
    Paused(Resource),
    /// An answer with a status that is not a success.
    #[error("the provider's {resource} answered with status {status}")]
    Status {
        /// What was asked for.
        resource: Resource,
        /// The HTTP status.
        status: u16,
    },
    /// The answer is larger than the limit; the rest was not read.
    #[error("the answer of the provider's {0} is too large")]
    TooLarge(Resource),
    /// The published document or keys are not the JSON expected.
    #[error("the provider's {resource} could not be understood")]
    NotUnderstood {
        /// What was asked for.
        resource: Resource,
        /// serde's error; both documents are public.
        #[source]
        source: serde_json::Error,
    },
    /// The token endpoint's answer is not JSON with an id token.
    #[error("the token endpoint's answer holds no id token")]
    NoIdToken,
    /// The published document names another issuer than the configured one.
    #[error("the provider's published document names another issuer than the one configured")]
    OtherIssuer,
    /// An address in the published document is not `https`.
    #[error("the provider's published document gives an address that is not https: {0}")]
    InsecureAddress(&'static str),
    /// The provider takes the client secret neither by HTTP Basic nor in the body.
    #[error("the provider takes the client secret in no way this crate knows")]
    NoClientAuthentication,
    /// The provider refused the application itself: a wrong client id, or a client secret that
    /// is wrong or has expired.
    #[error("the provider refused the client id or the client secret (wrong, or expired)")]
    ClientRefused,
    /// The provider refused the code: spent, expired, or begun elsewhere.
    #[error("the provider refused the code")]
    CodeRefused,
    /// The id token was refused.
    #[error("the id token was refused")]
    Token(#[from] TokenRefusal),
}

/// The lowest status that says the server failed.
const SERVER_ERROR: u16 = 500;
/// The status of a server that has had too many requests.
const TOO_MANY_REQUESTS: u16 = 429;

impl OidcError {
    /// What the failure means for the person signing in.
    pub fn kind(&self) -> OidcErrorKind {
        match self {
            Self::Unreachable { .. } | Self::Paused(_) => OidcErrorKind::Unreachable,
            Self::Status { status, .. }
                if *status >= SERVER_ERROR || *status == TOO_MANY_REQUESTS =>
            {
                OidcErrorKind::Unreachable
            }
            Self::CodeRefused | Self::Token(_) => OidcErrorKind::Refused,
            Self::HttpClient(_)
            | Self::SignaturesTaken
            | Self::InvalidIssuer
            | Self::Status { .. }
            | Self::TooLarge(_)
            | Self::NotUnderstood { .. }
            | Self::NoIdToken
            | Self::OtherIssuer
            | Self::InsecureAddress(_)
            | Self::NoClientAuthentication
            | Self::ClientRefused => OidcErrorKind::Misconfigured,
        }
    }
}

/// Why an id token (or the answer that came with the code) was refused, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TokenRefusal {
    /// Not three base64url parts of JSON, a claim of the wrong type, or an algorithm that is no
    /// signature at all (`none`).
    #[error("it is malformed")]
    Malformed,
    /// Signed with an algorithm outside the allow-list.
    #[error("its algorithm is not allowed")]
    AlgorithmNotAllowed,
    /// Its header says an extension must be understood (`crit`); this crate knows none.
    #[error("its header demands an extension")]
    CriticalExtension,
    /// Its header does not say which key signed it.
    #[error("it names no key")]
    NoKeyId,
    /// The provider publishes no key with its key id.
    #[error("the provider publishes no such key")]
    UnknownKey,
    /// The key it names is of another type, or for another algorithm.
    #[error("the key it names is not for its algorithm")]
    KeyMismatch,
    /// The signature is wrong.
    #[error("its signature is wrong")]
    BadSignature,
    /// Issued by somebody else.
    #[error("its issuer is another")]
    WrongIssuer,
    /// Issued for another application.
    #[error("its audience is another")]
    WrongAudience,
    /// Issued to another application (`azp`), or for several without saying to which.
    #[error("the party it was issued to is another")]
    WrongParty,
    /// Expired.
    #[error("it has expired")]
    Expired,
    /// Not valid yet (`nbf`).
    #[error("it is not valid yet")]
    NotYetValid,
    /// Issued in the future (`iat`).
    #[error("it was issued in the future")]
    IssuedInTheFuture,
    /// A claim every id token has is missing.
    #[error("it has no {0} claim")]
    MissingClaim(&'static str),
    /// Not made for this sign-in.
    #[error("its nonce is not this sign-in's")]
    WrongNonce,
    /// Its subject is empty, too long or holds control characters.
    #[error("its subject is not usable")]
    BadSubject,
    /// Issued by another directory than the issuer's (`tid`), or the issuer names no directory.
    #[error("its directory is not the issuer's")]
    WrongDirectory,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_in_trouble_is_not_a_refused_sign_in() {
        let status = |status| OidcError::Status { resource: Resource::Token, status };
        for (error, kind) in [
            (status(503), OidcErrorKind::Unreachable),
            (status(429), OidcErrorKind::Unreachable),
            (status(404), OidcErrorKind::Misconfigured),
            (OidcError::Paused(Resource::Keys), OidcErrorKind::Unreachable),
            (OidcError::ClientRefused, OidcErrorKind::Misconfigured),
            (OidcError::CodeRefused, OidcErrorKind::Refused),
            (OidcError::Token(TokenRefusal::Expired), OidcErrorKind::Refused),
        ] {
            assert_eq!(error.kind(), kind, "{error:?}");
        }
    }
}
