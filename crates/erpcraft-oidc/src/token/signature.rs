// SPDX-License-Identifier: AGPL-3.0-only
//! Whose signature a token carries, and whether it is good. `jsonwebtoken` takes the token apart
//! and calls the back end of `crate::crypto`; its checks of the claims are switched off, because
//! they read the system's clock and pass over a claim that is missing: `check.rs` makes them all.
//!
//! Its errors can repeat parts of the token, so none is kept.

use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};

use super::claims::Claims;
use crate::error::TokenRefusal;
use crate::keys::is_allowed;

/// The id of the key `token` says it was signed with, and the algorithm: read from its header,
/// which nothing vouches for yet.
///
/// # Errors
/// [`TokenRefusal`]: a malformed header, an algorithm outside the allow-list, an extension that
/// must be understood, or no key id.
pub(crate) fn signing_key(token: &str) -> Result<(String, Algorithm), TokenRefusal> {
    let header = decode_header(token).map_err(|_secret| TokenRefusal::Malformed)?;
    if !is_allowed(header.alg) {
        return Err(TokenRefusal::AlgorithmNotAllowed);
    }
    if header.crit.is_some() {
        return Err(TokenRefusal::CriticalExtension);
    }
    Ok((header.kid.ok_or(TokenRefusal::NoKeyId)?, header.alg))
}

/// The claims of `token`, once its signature by `key` with `algorithm` is found good.
///
/// # Errors
/// [`TokenRefusal::BadSignature`] or [`TokenRefusal::Malformed`].
pub(crate) fn read_claims(
    token: &str,
    key: &DecodingKey,
    algorithm: Algorithm,
) -> Result<Claims, TokenRefusal> {
    let mut validation = Validation::new(algorithm);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.validate_aud = false;
    decode::<Claims>(token, key, &validation).map(|token| token.claims).map_err(|error| match error
        .kind()
    {
        ErrorKind::InvalidSignature => TokenRefusal::BadSignature,
        _ => TokenRefusal::Malformed,
    })
}
