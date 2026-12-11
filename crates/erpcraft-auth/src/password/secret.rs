// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/auth.py),
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! A password as typed, and the policy a new one must meet.
//!
//! - [`Password`] prints nothing of itself in `Debug` and is wiped from memory when dropped.
//! - Frappe refuses a password longer than 512 bytes at sign-in (`MAX_PASSWORD_SIZE`) so nobody
//!   can make the server hash megabytes; [`MAX_PASSWORD_BYTES`] is the same cap.
//! - The policy for a new password follows OWASP ASVS: a length range and no composition rules
//!   (no "one digit, one capital"), which make passwords weaker, not stronger. Frappe scores
//!   strength with zxcvbn instead; ERPCraft leaves that out for now.

use std::fmt;

use thiserror::Error;
use zeroize::Zeroizing;

/// Longest password, in bytes, that sign-in will hash (Frappe's `MAX_PASSWORD_SIZE`).
pub const MAX_PASSWORD_BYTES: usize = 512;

/// Fewest characters a new password may have (OWASP ASVS 4.0, 2.1.1).
pub const MIN_PASSWORD_CHARS: usize = 12;

/// Most characters a new password may have: ASVS asks that at least 64 be allowed (2.1.2).
pub const MAX_PASSWORD_CHARS: usize = 128;

/// A password as typed. Never printed, never cloned, and zeroed in memory when dropped.
pub struct Password(Zeroizing<String>);

impl Password {
    /// Wraps a password as typed. Nothing is trimmed: spaces are part of a password.
    pub fn new(typed: String) -> Self {
        Self(Zeroizing::new(typed))
    }

    /// The password's bytes, for hashing.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    /// `true` if it is longer than sign-in will hash.
    pub(crate) fn exceeds_sign_in_cap(&self) -> bool {
        self.0.len() > MAX_PASSWORD_BYTES
    }

    /// Checks a new password against the policy.
    ///
    /// # Errors
    /// The first rule it breaks.
    pub fn check_policy(&self) -> Result<(), PolicyViolation> {
        let chars = self.0.chars().count();
        if chars < MIN_PASSWORD_CHARS {
            return Err(PolicyViolation::TooShort { min: MIN_PASSWORD_CHARS });
        }
        if chars > MAX_PASSWORD_CHARS || self.exceeds_sign_in_cap() {
            return Err(PolicyViolation::TooLong { max: MAX_PASSWORD_CHARS });
        }
        Ok(())
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

/// A rule of the password policy that a new password breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PolicyViolation {
    /// Fewer characters than the policy allows.
    #[error("it must have at least {min} characters")]
    TooShort {
        /// The fewest allowed.
        min: usize,
    },
    /// More characters (or bytes) than the policy allows.
    #[error("it must have at most {max} characters")]
    TooLong {
        /// The most allowed.
        max: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_password() {
        let password = Password::new("correct horse battery staple".to_owned());
        let printed = format!("{password:?}");
        assert!(!printed.contains("horse"), "{printed}");
    }

    #[test]
    fn policy_takes_lengths_inside_the_range() {
        for typed in ["a".repeat(MIN_PASSWORD_CHARS), "é".repeat(MAX_PASSWORD_CHARS)] {
            assert_eq!(Password::new(typed).check_policy(), Ok(()));
        }
    }

    #[test]
    fn policy_refuses_short_and_long_passwords() {
        let short = Password::new("a".repeat(MIN_PASSWORD_CHARS - 1));
        let too_short = PolicyViolation::TooShort { min: MIN_PASSWORD_CHARS };
        assert_eq!(short.check_policy(), Err(too_short));
        let long = Password::new("a".repeat(MAX_PASSWORD_CHARS + 1));
        let too_long = PolicyViolation::TooLong { max: MAX_PASSWORD_CHARS };
        assert_eq!(long.check_policy(), Err(too_long));
    }

    #[test]
    fn spaces_count_and_are_kept() {
        let padded = Password::new(format!("  {}  ", "a".repeat(MIN_PASSWORD_CHARS - 4)));
        assert_eq!(padded.check_policy(), Ok(()));
        assert_eq!(padded.as_bytes().first(), Some(&b' '));
    }

    #[test]
    fn sign_in_cap_is_in_bytes() {
        assert!(!Password::new("a".repeat(MAX_PASSWORD_BYTES)).exceeds_sign_in_cap());
        assert!(Password::new("a".repeat(MAX_PASSWORD_BYTES + 1)).exceeds_sign_in_cap());
    }
}
