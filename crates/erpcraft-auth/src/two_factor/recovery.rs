// SPDX-License-Identifier: AGPL-3.0-only
//! Recovery codes: what lets a user who lost their authenticator in.
//!
//! - Ten at a time, each 10 random bytes from the operating system (80 bits), written as 16 base32
//!   characters and shown in groups of four (`XXXX-XXXX-XXXX-XXXX`).
//! - Stored only as the SHA-256 of the 16 characters: with 80 random bits nobody finds a code by
//!   trying hashes, so a fast hash is right, as for tokens.
//! - Typed back with or without the hyphens, with spaces, in any case.
//! - [`RecoveryCodes`] shows them once; `Debug` shows nothing, and they are wiped from memory when
//!   dropped. They are never stored or logged.

use std::fmt;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::base32;
use crate::error::AuthError;

/// Recovery codes made at a time.
pub(crate) const RECOVERY_CODE_COUNT: usize = 10;

/// Random bytes in a recovery code.
const RECOVERY_CODE_BYTES: usize = 10;

/// Base32 characters in a recovery code.
const RECOVERY_CODE_CHARS: usize = 16;

/// Characters between two hyphens as a code is shown.
const GROUP_CHARS: usize = 4;

/// Bytes of a stored code's hash.
pub(crate) const CODE_HASH_BYTES: usize = 32;

/// Recovery codes just made, to be shown to the user once. `Debug` shows nothing; wiped from
/// memory when dropped.
pub struct RecoveryCodes(Zeroizing<Vec<String>>);

impl RecoveryCodes {
    /// The codes, each as `XXXX-XXXX-XXXX-XXXX`. They can't be shown again later.
    #[must_use]
    pub fn expose(&self) -> &[String] {
        &self.0
    }
}

impl fmt::Debug for RecoveryCodes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryCodes(<redacted>)")
    }
}

/// [`RECOVERY_CODE_COUNT`] new codes and the hashes to store.
///
/// # Errors
/// [`AuthError::Random`] if the operating system gives no randomness.
pub(crate) fn generate() -> Result<(RecoveryCodes, Vec<[u8; CODE_HASH_BYTES]>), AuthError> {
    let mut codes = Zeroizing::new(Vec::with_capacity(RECOVERY_CODE_COUNT));
    let mut hashes = Vec::with_capacity(RECOVERY_CODE_COUNT);
    for _ in 0..RECOVERY_CODE_COUNT {
        let mut bytes = Zeroizing::new([0_u8; RECOVERY_CODE_BYTES]);
        getrandom::fill(bytes.as_mut_slice()).map_err(AuthError::Random)?;
        let plain = Zeroizing::new(base32::encode(bytes.as_slice()));
        hashes.push(hash_of(&plain));
        codes.push(grouped(&plain));
    }
    Ok((RecoveryCodes(codes), hashes))
}

/// The hash a typed recovery code is stored by; `None` when what was typed can't be one.
pub(crate) fn hash_of_typed(typed: &str) -> Option<[u8; CODE_HASH_BYTES]> {
    let plain: Zeroizing<String> = Zeroizing::new(
        typed
            .chars()
            .filter(|c| *c != '-' && !c.is_whitespace())
            .map(|c| c.to_ascii_uppercase())
            .collect(),
    );
    let is_code = plain.len() == RECOVERY_CODE_CHARS && plain.bytes().all(base32::is_digit);
    is_code.then(|| hash_of(&plain))
}

/// The SHA-256 of a code's 16 characters.
fn hash_of(plain: &str) -> [u8; CODE_HASH_BYTES] {
    Sha256::digest(plain.as_bytes()).into()
}

/// `plain` with a hyphen after every [`GROUP_CHARS`] characters but the last.
fn grouped(plain: &str) -> String {
    let mut shown = String::new();
    for (at, character) in plain.chars().enumerate() {
        if at > 0 && at.checked_rem(GROUP_CHARS) == Some(0) {
            shown.push('-');
        }
        shown.push(character);
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_codes_of_four_groups_of_four_each_with_its_hash() {
        let (codes, hashes) = generate().unwrap();
        assert_eq!(codes.expose().len(), RECOVERY_CODE_COUNT);
        assert_eq!(hashes.len(), RECOVERY_CODE_COUNT);
        for (code, hash) in codes.expose().iter().zip(&hashes) {
            let groups: Vec<&str> = code.split('-').collect();
            assert_eq!(groups.len(), 4, "{code}");
            assert!(groups.iter().all(|group| group.len() == GROUP_CHARS), "{code}");
            let digest = Sha256::digest(code.replace('-', "").as_bytes());
            assert_eq!(hash.as_slice(), digest.as_slice());
        }
        let mut distinct = hashes.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), RECOVERY_CODE_COUNT);
    }

    #[test]
    fn a_code_reads_the_same_without_hyphens_in_any_case() {
        // The SHA-256 of `ABCDEFGH234567QR`, from Python's hashlib.
        let expected = "b0c587a4b8f716eeb4fb254c4f5ea8f0a3b1f23a2a09f93fb3761eeaab295cdb";
        for typed in [
            "ABCD-EFGH-2345-67QR",
            "abcdefgh234567qr",
            "AbCd EfGh 2345 67qr",
            " abcd-efgh-2345-67qr\n",
        ] {
            assert_eq!(
                hash_of_typed(typed).map(hex::encode).as_deref(),
                Some(expected),
                "{typed:?}"
            );
        }
    }

    #[test]
    fn what_can_not_be_a_code_has_no_hash() {
        let typed_texts =
            ["", "ABCD-EFGH-2345-67Q", "ABCD-EFGH-2345-67QRS", "ABCD-EFGH-2345-6701", "123456"];
        for typed in typed_texts {
            assert_eq!(hash_of_typed(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn debug_shows_no_code() {
        let (codes, _) = generate().unwrap();
        let shown = format!("{codes:?}");
        assert_eq!(shown, "RecoveryCodes(<redacted>)");
    }

    #[test]
    fn grouping_puts_a_hyphen_between_groups_only() {
        assert_eq!(grouped("ABCDEFGH23456789"), "ABCD-EFGH-2345-6789");
    }
}
