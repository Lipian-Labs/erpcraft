// SPDX-License-Identifier: AGPL-3.0-only
//! Passwords: the typed secret and its policy ([`Password`]), and argon2id hashing
//! ([`hash_password`], [`verify_password`]).

mod hash;
mod secret;

pub use hash::{
    ARGON2_ITERATIONS, ARGON2_LANES, ARGON2_MEMORY_KIB, StoredHash, dummy_hash, hash_password,
    verify_password,
};
pub use secret::{
    MAX_PASSWORD_BYTES, MAX_PASSWORD_CHARS, MIN_PASSWORD_CHARS, Password, PolicyViolation,
};
