// SPDX-License-Identifier: AGPL-3.0-only
//! [`IdempotencyKey`]: what makes a write safe to send again. The client makes one per write
//! (128 random bits from the system, the Web Crypto API in a browser, as 32 lower case hex
//! digits) and repeats it on every retry; a caller may make or keep one itself, to send the same
//! change again later ([`crate::Client::with_idempotency_key`]), and every failed write carries
//! the key it used ([`crate::ClientError::idempotency_key`]).

use std::fmt;

use erpcraft_api::MAX_KEY_LENGTH;

use crate::error::ClientError;

/// Random bytes in a key: 128 bits, as many as a UUID's, so two keys never meet.
const KEY_BYTES: usize = 16;

/// The key of one intended change: the same key on every send of that change, a new key for
/// any other. Not a secret.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// A fresh random key.
    ///
    /// # Errors
    /// [`ClientError::Random`] when the system gives no random bytes.
    pub fn random() -> Result<Self, ClientError> {
        let mut bytes = [0_u8; KEY_BYTES];
        getrandom::fill(&mut bytes).map_err(ClientError::Random)?;
        Ok(Self(hex(&bytes)))
    }

    /// `key` as an idempotency key: 1 to `erpcraft_api::MAX_KEY_LENGTH` bytes of visible ASCII,
    /// as the server takes them (a key a failed write gave back, kept by the caller).
    ///
    /// # Errors
    /// [`ClientError::InvalidIdempotencyKey`] for anything else.
    pub fn parse(key: &str) -> Result<Self, ClientError> {
        let visible = key.bytes().all(|byte| byte.is_ascii_graphic());
        if key.is_empty() || key.len() > MAX_KEY_LENGTH || !visible {
            return Err(ClientError::InvalidIdempotencyKey);
        }
        Ok(Self(key.to_owned()))
    }

    /// The key as sent in the `idempotency-key` header.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for IdempotencyKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("IdempotencyKey").field(&self.0).finish()
    }
}

impl fmt::Display for IdempotencyKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// `bytes` as lower case hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::encode;

    #[test]
    fn keys_are_32_hex_digits_and_differ() {
        let first = IdempotencyKey::random().unwrap();
        let second = IdempotencyKey::random().unwrap();
        assert_eq!(first.as_str().len(), 32);
        let lower_hex = |byte: u8| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase();
        assert!(first.as_str().bytes().all(lower_hex));
        assert_eq!(encode(first.as_str()), first.as_str());
        assert_ne!(first, second);
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    #[test]
    fn a_kept_key_is_taken_back_only_as_the_server_takes_keys() {
        let kept = IdempotencyKey::random().unwrap();
        assert_eq!(IdempotencyKey::parse(kept.as_str()).unwrap(), kept);
        let too_long = "k".repeat(MAX_KEY_LENGTH.saturating_add(1));
        for key in ["", "has space", "tab\t", "ü", too_long.as_str()] {
            let refused = IdempotencyKey::parse(key);
            assert!(matches!(refused, Err(ClientError::InvalidIdempotencyKey)), "{key:?}");
        }
    }
}
