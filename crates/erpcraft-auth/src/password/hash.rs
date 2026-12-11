// SPDX-License-Identifier: AGPL-3.0-only
//! Password hashing with argon2id, stored as PHC strings (`$argon2id$v=19$m=…,t=…,p=…$salt$hash`).
//!
//! The parameters are OWASP's minimum for argon2id (Password Storage Cheat Sheet): 19 MiB of
//! memory, 2 iterations, 1 lane. Each stored string carries the parameters it was made with, so
//! raising them later still verifies older hashes. Frappe stores passwords with passlib
//! (pbkdf2-sha256 or argon2 by setting); ERPCraft always uses argon2id.
//!
//! Hashing is slow on purpose (tens of milliseconds): the service runs it on tokio's blocking
//! threads, never on the async ones.

use std::fmt;

use argon2::password_hash::{self, SaltString};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};

use super::secret::Password;
use crate::error::AuthError;

/// Memory per hash in KiB: 19 MiB, OWASP's minimum for argon2id.
pub const ARGON2_MEMORY_KIB: u32 = 19_456;

/// Passes over the memory: OWASP's minimum with 19 MiB.
pub const ARGON2_ITERATIONS: u32 = 2;

/// Degree of parallelism.
pub const ARGON2_LANES: u32 = 1;

/// Bytes of random salt per hash (the PHC recommendation).
const SALT_BYTES: usize = 16;

/// What the service checks a password against when the email has no user (or no password), so
/// a refusal takes as long either way. Nobody's password: it is never stored.
const DUMMY_PASSWORD: &str = "erpcraft: no user has this password";

/// A stored password hash (a PHC string). `Debug` prints nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredHash(String);

impl StoredHash {
    /// A hash read back from the database.
    pub(crate) fn from_phc(phc: String) -> Self {
        Self(phc)
    }

    /// The PHC string, to store.
    pub(crate) fn as_phc(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for StoredHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredHash(<redacted>)")
    }
}

/// argon2id with ERPCraft's parameters.
fn hasher() -> Result<Argon2<'static>, AuthError> {
    let params = Params::new(ARGON2_MEMORY_KIB, ARGON2_ITERATIONS, ARGON2_LANES, None)
        .map_err(AuthError::HashingParameters)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Hashes `password` with a fresh random salt.
///
/// # Errors
/// [`AuthError::Random`] if the operating system gives no randomness, [`AuthError::Hashing`] if
/// argon2 fails.
pub fn hash_password(password: &Password) -> Result<StoredHash, AuthError> {
    let mut salt_bytes = [0_u8; SALT_BYTES];
    getrandom::fill(&mut salt_bytes).map_err(AuthError::Random)?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(AuthError::Hashing)?;
    let hash = hasher()?.hash_password(password.as_bytes(), &salt).map_err(AuthError::Hashing)?;
    Ok(StoredHash(hash.to_string()))
}

/// `true` if `password` is the one `stored` was made from. argon2 compares the outputs in
/// constant time (`password_hash::Output`'s equality is built on `subtle`).
///
/// # Errors
/// [`AuthError::Hashing`] if `stored` is not a PHC string argon2 can read, or holds no hash.
pub fn verify_password(password: &Password, stored: &StoredHash) -> Result<bool, AuthError> {
    let parsed = PasswordHash::new(&stored.0).map_err(AuthError::Hashing)?;
    // A PHC string may leave the hash out; argon2 would call that a wrong password, which hides a
    // damaged row behind an ordinary refusal.
    if parsed.hash.is_none() {
        return Err(AuthError::Hashing(password_hash::Error::PhcStringField));
    }
    match hasher()?.verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(password_hash::Error::Password) => Ok(false),
        Err(other) => Err(AuthError::Hashing(other)),
    }
}

/// A hash of a password nobody has, made with the current parameters, to verify against when
/// there is no real hash.
///
/// # Errors
/// As [`hash_password`].
pub fn dummy_hash() -> Result<StoredHash, AuthError> {
    hash_password(&Password::new(DUMMY_PASSWORD.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(typed: &str) -> Password {
        Password::new(typed.to_owned())
    }

    #[test]
    fn a_hash_verifies_its_own_password() {
        let stored = hash_password(&password("correct horse battery staple")).unwrap();
        assert!(verify_password(&password("correct horse battery staple"), &stored).unwrap());
    }

    #[test]
    fn a_hash_refuses_another_password() {
        let stored = hash_password(&password("correct horse battery staple")).unwrap();
        assert!(!verify_password(&password("correct horse battery stapler"), &stored).unwrap());
    }

    #[test]
    fn hashes_are_argon2id_with_the_named_parameters() {
        let stored = hash_password(&password("correct horse battery staple")).unwrap();
        let prefix =
            format!("$argon2id$v=19$m={ARGON2_MEMORY_KIB},t={ARGON2_ITERATIONS},p={ARGON2_LANES}$");
        assert!(stored.as_phc().starts_with(&prefix), "{}", stored.as_phc());
    }

    #[test]
    fn the_same_password_gets_a_new_salt_each_time() {
        let first = hash_password(&password("correct horse battery staple")).unwrap();
        let second = hash_password(&password("correct horse battery staple")).unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn debug_never_shows_the_hash() {
        let stored = hash_password(&password("correct horse battery staple")).unwrap();
        let printed = format!("{stored:?}");
        assert!(!printed.contains("argon2"), "{printed}");
        assert!(!printed.contains(stored.as_phc()), "{printed}");
    }

    #[test]
    fn a_damaged_hash_is_an_error_not_a_match() {
        let damaged = StoredHash::from_phc("$argon2id$not-a-hash".to_owned());
        assert!(verify_password(&password("anything at all"), &damaged).is_err());
    }

    #[test]
    fn the_dummy_hash_refuses_an_ordinary_password() {
        let dummy = dummy_hash().unwrap();
        assert!(!verify_password(&password("correct horse battery staple"), &dummy).unwrap());
    }
}
