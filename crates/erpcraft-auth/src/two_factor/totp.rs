// SPDX-License-Identifier: AGPL-3.0-only
//! Time-based one-time codes (RFC 6238, over HOTP, RFC 4226), as pure functions of a secret, a code
//! and a time.
//!
//! HMAC-SHA1, 6 digits, 30-second steps: what authenticator apps make, many of them whatever an
//! `otpauth` URI asks for. HMAC-SHA1 is not weakened by SHA-1's collisions. A code is taken for the
//! current step and one either side, so a phone's clock may be 30 seconds off; the three are always
//! all compared, in constant time, so the time an answer takes says nothing about which one, if
//! any, matched. That a step works once is the caller's (`store.rs`).

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;

use crate::clock::Timestamp;

/// Seconds in one step.
const STEP_SECONDS: i64 = 30;

/// Microseconds in a second.
const MICROS_PER_SECOND: i64 = 1_000_000;

/// Digits in a code.
pub(crate) const CODE_DIGITS: usize = 6;

/// Ten to the power of [`CODE_DIGITS`].
const CODE_MODULUS: u32 = 1_000_000;

/// The bits of the dynamically truncated value (RFC 4226, section 5.3).
const TRUNCATION_MASK: u32 = 0x7fff_ffff;

/// The low four bits of the digest's last byte give the offset (RFC 4226, section 5.3).
const OFFSET_MASK: u8 = 0x0f;

/// Bytes the truncation reads.
const TRUNCATED_BYTES: usize = 4;

/// The step `at` falls in; `None` before 1970, when no code is valid.
pub(crate) fn step_at(at: Timestamp) -> Option<u64> {
    let seconds = at.unix_micros().checked_div_euclid(MICROS_PER_SECOND)?;
    let step = seconds.checked_div_euclid(STEP_SECONDS)?;
    u64::try_from(step).ok()
}

/// The code of `step` for `secret`, as a number below 10^6; `None` only if HMAC refused the key,
/// which it never does.
pub(crate) fn code_for(secret: &[u8], step: u64) -> Option<u32> {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(secret).ok()?;
    Mac::update(&mut mac, &step.to_be_bytes());
    let output = mac.finalize().into_bytes();
    let digest: &[u8] = output.as_slice();
    let offset = usize::from(*digest.last()? & OFFSET_MASK);
    let window = digest.get(offset..offset.checked_add(TRUNCATED_BYTES)?)?;
    let word: [u8; TRUNCATED_BYTES] = window.try_into().ok()?;
    (u32::from_be_bytes(word) & TRUNCATION_MASK).checked_rem(CODE_MODULUS)
}

/// The code of `step` for `secret` as six digits, as an authenticator app shows it.
pub(crate) fn code_text(secret: &[u8], step: u64) -> Option<String> {
    code_for(secret, step).map(|code| format!("{code:06}"))
}

/// The six digits typed, without the spaces some apps show in the middle; `None` for anything
/// else.
pub(crate) fn parse_code(typed: &str) -> Option<u32> {
    let digits: String = typed.chars().filter(|c| *c != ' ').collect();
    let is_code = digits.len() == CODE_DIGITS && digits.bytes().all(|b| b.is_ascii_digit());
    if is_code { digits.parse().ok() } else { None }
}

/// `true` when `typed` has the shape of a code (six digits), not of a recovery code.
pub(crate) fn looks_like_code(typed: &str) -> bool {
    parse_code(typed).is_some()
}

/// The step, among the one before `now_step`, `now_step` and the one after, whose code is
/// `typed`; the latest if more than one is. Every candidate is computed and compared.
pub(crate) fn matching_step(secret: &[u8], typed: &str, now_step: u64) -> Option<u64> {
    let typed = parse_code(typed)?.to_be_bytes();
    let candidates = [now_step.checked_sub(1), Some(now_step), now_step.checked_add(1)];
    let mut found = None;
    for step in candidates.into_iter().flatten() {
        let expected = code_for(secret, step).map(u32::to_be_bytes);
        let is_match = expected
            .is_some_and(|expected| bool::from(expected.as_slice().ct_eq(typed.as_slice())));
        if is_match {
            found = Some(step);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238, appendix B: the SHA-1 seed.
    const SEED: &[u8] = b"12345678901234567890";

    fn at_seconds(seconds: i64) -> Timestamp {
        Timestamp::from_unix_micros(seconds.checked_mul(MICROS_PER_SECOND).unwrap())
    }

    /// RFC 6238, appendix B, the SHA-1 rows: the time and the 8-digit TOTP. The six digits an app
    /// shows are the last six of those (both are the same value modulo a power of ten).
    const VECTORS: [(i64, &str); 6] = [
        (59, "94287082"),
        (1_111_111_109, "07081804"),
        (1_111_111_111, "14050471"),
        (1_234_567_890, "89005924"),
        (2_000_000_000, "69279037"),
        (20_000_000_000, "65353130"),
    ];

    #[test]
    fn the_rfc_6238_sha1_vectors_give_their_last_six_digits() {
        for (seconds, eight) in VECTORS {
            let step = step_at(at_seconds(seconds)).unwrap();
            assert_eq!(code_text(SEED, step).unwrap(), eight[2..], "at {seconds}");
        }
    }

    #[test]
    fn steps_are_thirty_seconds_from_the_epoch() {
        assert_eq!(step_at(at_seconds(0)), Some(0));
        assert_eq!(step_at(at_seconds(29)), Some(0));
        assert_eq!(step_at(at_seconds(30)), Some(1));
        assert_eq!(step_at(Timestamp::from_unix_micros(29_999_999)), Some(0));
        assert_eq!(step_at(Timestamp::from_unix_micros(-1)), None);
    }

    #[test]
    fn a_code_works_one_step_either_side_and_no_further() {
        let now = 1_000;
        for (step, expected) in [(999, Some(999)), (1_000, Some(1_000)), (1_001, Some(1_001))] {
            let typed = code_text(SEED, step).unwrap();
            assert_eq!(matching_step(SEED, &typed, now), expected, "step {step}");
        }
        for step in [998, 1_002] {
            let typed = code_text(SEED, step).unwrap();
            let found = matching_step(SEED, &typed, now);
            // Another step may share the code by chance; it is then that step, never this one.
            assert_ne!(found, Some(step), "step {step}");
        }
    }

    #[test]
    fn the_first_step_has_no_step_before_it() {
        let typed = code_text(SEED, 0).unwrap();
        assert_eq!(matching_step(SEED, &typed, 0), Some(0));
    }

    #[test]
    fn codes_are_six_digits_with_spaces_allowed() {
        assert_eq!(parse_code("012345"), Some(12_345));
        assert_eq!(parse_code("012 345"), Some(12_345));
        for typed in ["", "12345", "1234567", "12345a", "١٢٣٤٥٦", "-12345"] {
            assert_eq!(parse_code(typed), None, "{typed:?}");
        }
        assert!(looks_like_code("123456"));
        assert!(!looks_like_code("ABCD-EFGH-IJKL-MNOP"));
    }

    #[test]
    fn another_secret_gives_another_code() {
        let step = 1_000;
        let typed = code_text(SEED, step).unwrap();
        assert!(matching_step(b"another secret of twenty", &typed, step).is_none());
    }
}
