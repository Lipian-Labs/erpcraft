// SPDX-License-Identifier: AGPL-3.0-only
//! [`TwoFactorKey`]: the key every user's TOTP secret is derived from, so the secret itself is
//! never stored.
//!
//! - The key is 32 bytes, kept by the servers in a file (`two-factor-key` in
//!   `ERPCRAFT_SECRETS_DIR`, read by erpcraft-server) as 64 hexadecimal digits
//!   (`openssl rand -hex 32`). Every server of a deployment has the same one.
//! - A user's secret is the first 20 bytes of HMAC-SHA256(key, "erpcraft two-factor v1" || the
//!   tenant's id as 8 bytes big-endian || the user's id as 8 bytes big-endian || the row's random
//!   32-byte salt). The database alone, or the key alone, gives no secret.
//! - The key's id is the first 8 bytes of SHA-256("erpcraft two-factor key id" || key), stored
//!   beside the salt, so a server with another key (or none) answers that the factor is unavailable
//!   instead of calling every code wrong.
//! - `Debug` shows nothing of the key, and it is wiped from memory when dropped.

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::ids::Principal;

/// Bytes in the key.
const KEY_BYTES: usize = 32;

/// Hexadecimal digits in the key's file.
const KEY_HEX_DIGITS: usize = 64;

/// Bytes of a factor's random salt.
pub(crate) const SALT_BYTES: usize = 32;

/// Bytes of a key's id.
pub(crate) const KEY_ID_BYTES: usize = 8;

/// Bytes of a TOTP secret: what RFC 4226 recommends for HMAC-SHA1, and what apps expect.
pub(crate) const SECRET_BYTES: usize = 20;

/// What a secret's derivation starts with, so the key derives nothing else by accident.
const SECRET_CONTEXT: &[u8] = b"erpcraft two-factor v1";

/// What a key's id is hashed with.
const KEY_ID_CONTEXT: &[u8] = b"erpcraft two-factor key id";

/// Why the text of a key was refused. Neither variant holds any of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TwoFactorKeyError {
    /// Not 64 characters, once white space at the ends is taken off.
    #[error(
        "the two-factor key must be exactly 64 hexadecimal digits; make one with `openssl rand \
         -hex 32`"
    )]
    WrongLength,
    /// A character that is not a hexadecimal digit.
    #[error(
        "the two-factor key may hold only hexadecimal digits; make one with `openssl rand -hex 32`"
    )]
    NotHex,
}

/// The key TOTP secrets are derived from (see the module documentation). `Debug` shows nothing;
/// wiped from memory when dropped.
pub struct TwoFactorKey(Zeroizing<[u8; KEY_BYTES]>);

impl TwoFactorKey {
    /// The key written as `text`: 64 hexadecimal digits, either case, white space at the ends
    /// ignored (a file usually ends with a line break).
    ///
    /// # Errors
    /// [`TwoFactorKeyError`] saying what is wrong with the text, never repeating it.
    pub fn from_hex(text: &str) -> Result<Self, TwoFactorKeyError> {
        let digits = text.trim();
        if digits.len() != KEY_HEX_DIGITS {
            return Err(TwoFactorKeyError::WrongLength);
        }
        let mut bytes = Zeroizing::new([0_u8; KEY_BYTES]);
        hex::decode_to_slice(digits, bytes.as_mut_slice())
            .map_err(|_| TwoFactorKeyError::NotHex)?;
        Ok(Self(bytes))
    }

    /// The key's id, as stored beside each salt derived under it.
    pub(crate) fn id(&self) -> [u8; KEY_ID_BYTES] {
        let digest = Sha256::new()
            .chain_update(KEY_ID_CONTEXT)
            .chain_update(self.0.as_slice())
            .finalize();
        let mut id = [0_u8; KEY_ID_BYTES];
        copy_prefix(&mut id, digest.as_slice());
        id
    }

    /// `true` when `stored` is this key's id.
    pub(crate) fn is_the_one(&self, stored: &[u8]) -> bool {
        self.id().as_slice() == stored
    }

    /// The TOTP secret of `principal` with `salt`; `None` only if HMAC refused the key, which it
    /// never does.
    pub(crate) fn secret_for(
        &self,
        principal: Principal,
        salt: &[u8],
    ) -> Option<Zeroizing<[u8; SECRET_BYTES]>> {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(self.0.as_slice()).ok()?;
        Mac::update(&mut mac, SECRET_CONTEXT);
        Mac::update(&mut mac, &principal.tenant_id.0.to_be_bytes());
        Mac::update(&mut mac, &principal.user_id.0.to_be_bytes());
        Mac::update(&mut mac, salt);
        let output = mac.finalize().into_bytes();
        let mut secret = Zeroizing::new([0_u8; SECRET_BYTES]);
        copy_prefix(secret.as_mut_slice(), output.as_slice());
        Some(secret)
    }
}

impl fmt::Debug for TwoFactorKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TwoFactorKey(<redacted>)")
    }
}

/// Fills `to` with the first bytes of `from`.
fn copy_prefix(to: &mut [u8], from: &[u8]) {
    for (to, from) in to.iter_mut().zip(from) {
        *to = *from;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{TenantId, UserId};

    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const OTHER_KEY: &str = "FFFEFDFCFBFAF9F8F7F6F5F4F3F2F1F0EFEEEDECEBEAE9E8E7E6E5E4E3E2E1E0";

    fn principal(tenant: i64, user: i64) -> Principal {
        Principal { tenant_id: TenantId(tenant), user_id: UserId(user) }
    }

    #[test]
    fn sixty_four_hex_digits_of_either_case_are_a_key() {
        assert!(TwoFactorKey::from_hex(KEY).is_ok());
        assert!(TwoFactorKey::from_hex(OTHER_KEY).is_ok());
        assert!(TwoFactorKey::from_hex(&format!("  {KEY}\n")).is_ok());
    }

    #[test]
    fn anything_else_is_refused_without_repeating_it() {
        let short = TwoFactorKey::from_hex(&KEY[1..]);
        assert_eq!(short.unwrap_err(), TwoFactorKeyError::WrongLength);
        let long = TwoFactorKey::from_hex(&format!("{KEY}0"));
        assert_eq!(long.unwrap_err(), TwoFactorKeyError::WrongLength);
        let not_hex = TwoFactorKey::from_hex(&format!("{}g", &KEY[1..]));
        let error = not_hex.unwrap_err();
        assert_eq!(error, TwoFactorKeyError::NotHex);
        assert!(!error.to_string().contains("0001"), "{error}");
    }

    #[test]
    fn debug_shows_nothing_of_the_key() {
        let key = TwoFactorKey::from_hex(KEY).unwrap();
        assert_eq!(format!("{key:?}"), "TwoFactorKey(<redacted>)");
    }

    #[test]
    fn a_key_knows_its_own_id_and_no_other() {
        let key = TwoFactorKey::from_hex(KEY).unwrap();
        let other = TwoFactorKey::from_hex(OTHER_KEY).unwrap();
        assert_eq!(key.id(), TwoFactorKey::from_hex(KEY).unwrap().id());
        assert!(key.is_the_one(&key.id()));
        assert!(!key.is_the_one(&other.id()));
        assert!(!key.is_the_one(&key.id()[1..]));
    }

    #[test]
    fn each_tenant_user_salt_and_key_derives_its_own_secret() {
        let key = TwoFactorKey::from_hex(KEY).unwrap();
        let other = TwoFactorKey::from_hex(OTHER_KEY).unwrap();
        let salt = [7_u8; SALT_BYTES];
        let secret = key.secret_for(principal(1, 2), &salt).unwrap();
        assert_eq!(*secret, *key.secret_for(principal(1, 2), &salt).unwrap());
        assert_ne!(*secret, *key.secret_for(principal(2, 2), &salt).unwrap());
        assert_ne!(*secret, *key.secret_for(principal(1, 3), &salt).unwrap());
        assert_ne!(*secret, *key.secret_for(principal(1, 2), &[8_u8; SALT_BYTES]).unwrap());
        assert_ne!(*secret, *other.secret_for(principal(1, 2), &salt).unwrap());
    }
}
