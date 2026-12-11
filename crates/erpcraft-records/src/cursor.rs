// SPDX-License-Identifier: AGPL-3.0-only
//! The list cursor: opaque to clients, here the id of the last record of a page after a version
//! letter (`i42`). Lists run in id order, so the next page is the records with a larger id
//! (keyset pagination: no offset, and a record added or removed meanwhile shifts nothing).
//!
//! Only what [`encode`] writes is read back: the letter, then a positive id in decimal without
//! a sign or leading zeros. Anything else is [`RecordError::BadCursor`].

use crate::error::RecordError;

/// The letter in front of every cursor this version writes.
const VERSION: char = 'i';

/// The longest cursor read: the letter and the 19 digits of `i64::MAX`.
const MAX_CURSOR_LENGTH: usize = 20;

/// The cursor of the page after the one that ended with the record `last_id`.
pub(crate) fn encode(last_id: i64) -> String {
    format!("{VERSION}{last_id}")
}

/// The id a cursor written by [`encode`] holds.
///
/// # Errors
/// [`RecordError::BadCursor`] for anything [`encode`] does not write.
pub(crate) fn decode(cursor: &str) -> Result<i64, RecordError> {
    if cursor.len() > MAX_CURSOR_LENGTH {
        return Err(RecordError::BadCursor);
    }
    let digits = cursor.strip_prefix(VERSION).ok_or(RecordError::BadCursor)?;
    let canonical = !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && !digits.starts_with('0');
    if !canonical {
        return Err(RecordError::BadCursor);
    }
    digits.parse::<i64>().map_err(|_| RecordError::BadCursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_back_what_it_writes() {
        for id in [1, 42, i64::MAX] {
            assert_eq!(decode(&encode(id)).unwrap(), id);
        }
        assert_eq!(encode(42), "i42");
    }

    #[test]
    fn refuses_anything_else() {
        let too_large = "i9223372036854775808";
        for bad in ["", "i", "42", "x42", "i042", "i-1", "i+1", "i0", "i4 2", too_large, "i1ä"] {
            assert!(matches!(decode(bad), Err(RecordError::BadCursor)), "{bad:?}");
        }
    }
}
