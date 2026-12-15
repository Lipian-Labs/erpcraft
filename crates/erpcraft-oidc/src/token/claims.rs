// SPDX-License-Identifier: AGPL-3.0-only
//! [`Claims`]: what an id token says, as sent. Every claim may be missing here; `check.rs` says
//! which must be there. A claim of another type than its own makes the token malformed, except
//! the two that only say whether an email was verified: there anything unexpected counts as "no".

use serde::Deserialize;
use serde_json::Value;

/// An id token's claims. It holds the nonce and personal data, so it has no `Debug`.
#[derive(Deserialize, Default, Clone)]
pub(crate) struct Claims {
    /// Who issued it.
    pub(crate) iss: Option<String>,
    /// The person, as the provider knows them to this application.
    pub(crate) sub: Option<String>,
    /// Whom it is for.
    pub(crate) aud: Option<Audience>,
    /// The application it was issued to.
    pub(crate) azp: Option<String>,
    /// When it expires, in whole seconds since the Unix epoch, like the next two.
    pub(crate) exp: Option<i64>,
    /// From when it is valid.
    pub(crate) nbf: Option<i64>,
    /// When it was issued.
    pub(crate) iat: Option<i64>,
    /// The nonce of the sign-in it was made for.
    pub(crate) nonce: Option<String>,
    /// Microsoft Entra ID: the person's id in their directory.
    pub(crate) oid: Option<String>,
    /// Microsoft Entra ID: the directory.
    pub(crate) tid: Option<String>,
    /// The person's email.
    pub(crate) email: Option<String>,
    /// Whether the provider verified the email.
    pub(crate) email_verified: Option<Value>,
    /// Microsoft Entra ID: whether the email's domain is one its owner verified.
    pub(crate) xms_edov: Option<Value>,
}

/// One recipient or several.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
pub(crate) enum Audience {
    /// One.
    One(String),
    /// Several, or a list of one.
    Several(Vec<String>),
}

impl Audience {
    /// Whether `client_id` is among them.
    pub(crate) fn includes(&self, client_id: &str) -> bool {
        match self {
            Self::One(one) => one == client_id,
            Self::Several(several) => several.iter().any(|one| one == client_id),
        }
    }

    /// Whether there is more than one.
    pub(crate) fn is_several(&self) -> bool {
        matches!(self, Self::Several(several) if several.len() > 1)
    }
}
