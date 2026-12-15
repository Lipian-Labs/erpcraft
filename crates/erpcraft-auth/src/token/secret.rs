// SPDX-License-Identifier: AGPL-3.0-only
//! Making opaque tokens, and the hash that is all the database ever keeps of one.
//!
//! A token is 32 bytes from the operating system's random source, shown to the client once
//! ([`IssuedToken::expose`]) and stored only as its SHA-256 ([`TokenHash`]). A fast hash is right
//! here, unlike for passwords: a token has 256 bits of entropy, so nobody can guess one by trying
//! hashes, and a slow hash would only slow every request. A stolen table of hashes gives no token.
//!
//! Tokens are found by their hash through a unique index, which compares bytes in no particular
//! time. That leaks nothing usable: an attacker would have to choose the hash, which means
//! finding a SHA-256 preimage. Comparisons of hashes in Rust are constant-time anyway
//! ([`TokenHash`]'s `PartialEq`).

use std::fmt;

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::kind::TokenKind;
use crate::error::AuthError;

/// Random bytes in a token.
pub const TOKEN_BYTES: usize = 32;

/// Hexadecimal digits after a token's prefix: two per byte.
const TOKEN_HEX_DIGITS: usize = 64;

/// Bytes of a SHA-256 digest.
const HASH_BYTES: usize = 32;

/// A token just made, to be handed to the client once. `Debug` prints nothing of it, and it is
/// wiped from memory when dropped.
pub struct IssuedToken(Zeroizing<String>);

impl IssuedToken {
    /// A fresh token of `kind` and its hash.
    ///
    /// # Errors
    /// [`AuthError::Random`] if the operating system gives no randomness.
    pub(crate) fn generate(kind: TokenKind) -> Result<(Self, TokenHash), AuthError> {
        let mut bytes = Zeroizing::new([0_u8; TOKEN_BYTES]);
        getrandom::fill(bytes.as_mut_slice()).map_err(AuthError::Random)?;
        let digits = Zeroizing::new(hex::encode(bytes.as_slice()));
        let mut text = Zeroizing::new(String::with_capacity(
            kind.prefix().len().saturating_add(TOKEN_HEX_DIGITS),
        ));
        text.push_str(kind.prefix());
        text.push_str(&digits);
        let hash = TokenHash::of_text(&text);
        Ok((Self(text), hash))
    }

    /// The token's text, to send to the client. It can't be recovered later.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for IssuedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IssuedToken(<redacted>)")
    }
}

/// The SHA-256 of a token's text: what the database stores and looks tokens up by.
#[derive(Clone, Copy)]
pub struct TokenHash([u8; HASH_BYTES]);

impl TokenHash {
    /// The hash of `presented` if it is a well-formed token of `kind`: its prefix, then exactly
    /// [`TOKEN_HEX_DIGITS`] lower-case hexadecimal digits. `None` otherwise, without hashing.
    pub fn of_presented(kind: TokenKind, presented: &str) -> Option<Self> {
        let digits = presented.strip_prefix(kind.prefix())?;
        let well_formed = digits.len() == TOKEN_HEX_DIGITS
            && digits.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        well_formed.then(|| Self::of_text(presented))
    }

    fn of_text(text: &str) -> Self {
        Self(Sha256::digest(text.as_bytes()).into())
    }

    /// The digest, to bind into SQL.
    pub(crate) fn to_bytes(self) -> [u8; HASH_BYTES] {
        self.0
    }
}

impl PartialEq for TokenHash {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_slice().ct_eq(other.0.as_slice()).into()
    }
}

impl Eq for TokenHash {}

impl fmt::Debug for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenHash(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_its_prefix_and_64_hex_digits() {
        let (token, _) = IssuedToken::generate(TokenKind::Access).unwrap();
        let digits = token.expose().strip_prefix("kat_").unwrap();
        assert_eq!(digits.len(), TOKEN_HEX_DIGITS);
        assert!(digits.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
    }

    #[test]
    fn the_presented_token_hashes_to_the_stored_hash() {
        let (token, stored) = IssuedToken::generate(TokenKind::Refresh).unwrap();
        assert_eq!(TokenHash::of_presented(TokenKind::Refresh, token.expose()), Some(stored));
    }

    #[test]
    fn two_tokens_differ() {
        let (first, first_hash) = IssuedToken::generate(TokenKind::Access).unwrap();
        let (second, second_hash) = IssuedToken::generate(TokenKind::Access).unwrap();
        assert_ne!(first.expose(), second.expose());
        assert_ne!(first_hash, second_hash);
    }

    #[test]
    fn a_token_of_another_kind_is_not_accepted() {
        let (token, _) = IssuedToken::generate(TokenKind::Refresh).unwrap();
        assert_eq!(TokenHash::of_presented(TokenKind::Access, token.expose()), None);
        assert_eq!(TokenHash::of_presented(TokenKind::ApiKey, token.expose()), None);
        assert_eq!(TokenHash::of_presented(TokenKind::AgentKey, token.expose()), None);
    }

    #[test]
    fn malformed_tokens_are_refused() {
        let good = format!("kat_{}", "a".repeat(TOKEN_HEX_DIGITS));
        assert!(TokenHash::of_presented(TokenKind::Access, &good).is_some());
        for bad in [
            String::new(),
            "kat_".to_owned(),
            format!("kat_{}", "a".repeat(TOKEN_HEX_DIGITS - 1)),
            format!("kat_{}", "a".repeat(TOKEN_HEX_DIGITS + 1)),
            format!("kat_{}", "A".repeat(TOKEN_HEX_DIGITS)),
            format!("kat_{}", "g".repeat(TOKEN_HEX_DIGITS)),
            format!(" kat_{}", "a".repeat(TOKEN_HEX_DIGITS)),
        ] {
            assert_eq!(TokenHash::of_presented(TokenKind::Access, &bad), None, "{bad:?}");
        }
    }

    #[test]
    fn debug_never_shows_the_token() {
        for kind in [TokenKind::ApiKey, TokenKind::AgentKey] {
            let (token, hash) = IssuedToken::generate(kind).unwrap();
            let printed = format!("{token:?} {hash:?}");
            let digits = token.expose().strip_prefix(kind.prefix()).unwrap();
            assert!(!printed.contains(digits), "{printed}");
        }
    }
}
