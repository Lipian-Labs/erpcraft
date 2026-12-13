// SPDX-License-Identifier: AGPL-3.0-only
//! A stored record's version: its row's `modified_at` as whole microseconds since the Unix
//! epoch ([`Stamp`]), read in the statement that reads the row, and given to callers as the
//! opaque `erpcraft_api::RecordVersion` whose token is that number in decimal.
//!
//! The value strictly increases on every update of the row: an update sets `modified_at` to the
//! later of the transaction's time and the old value plus one microsecond, under the row lock
//! the update holds (`crate::sql::write`), so a record never has the same version twice, even
//! when two changes share one transaction (whose `now()` does not move).

use std::error::Error;
use std::fmt;

use erpcraft_api::RecordVersion;

use crate::error::RecordError;

/// The SQL expression of a record row's version (`modified_at` in microseconds since the
/// epoch), on the table aliased `alias`, or unqualified when `alias` is empty. Exact: `extract`
/// returns `numeric` (Postgres 14 and later).
pub(crate) fn version_expr(alias: &str) -> String {
    let column = if alias.is_empty() {
        "\"modified_at\"".to_owned()
    } else {
        format!("{alias}.\"modified_at\"")
    };
    format!("(extract(epoch FROM {column}) * 1000000)::bigint")
}

/// A stored row's version as read from the database: microseconds since the epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp(pub(crate) i64);

impl Stamp {
    /// The version a caller is given: the number in decimal.
    ///
    /// # Errors
    /// [`RecordError::Database`] with a decode error if the decimal is not a version token,
    /// which a number never fails to be (at most 20 bytes of digits and `-`).
    pub(crate) fn version(self) -> Result<RecordVersion, RecordError> {
        RecordVersion::new(&self.0.to_string()).ok_or_else(|| {
            RecordError::Database(sqlx::Error::Decode(Box::new(UnreadableVersion(self.0))))
        })
    }

    /// `Ok` when no version is expected or `expected` is this one; the comparison is of the
    /// tokens, as the version is opaque to the caller.
    ///
    /// # Errors
    /// [`RecordError::PreconditionFailed`] when the record has another version.
    pub(crate) fn check(self, expected: Option<&RecordVersion>) -> Result<(), RecordError> {
        match expected {
            Some(expected) if expected.as_str() != self.0.to_string() => {
                Err(RecordError::PreconditionFailed)
            }
            _ => Ok(()),
        }
    }
}

/// A stored `modified_at` that could not be written as a version token.
#[derive(Debug)]
struct UnreadableVersion(i64);

impl fmt::Display for UnreadableVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the stored version {} is not a version token", self.0)
    }
}

impl Error for UnreadableVersion {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_is_given_as_its_decimal_microseconds() {
        let version = Stamp(1_765_612_345_678_901).version().unwrap();
        assert_eq!(version.as_str(), "1765612345678901");
        assert_eq!(Stamp(i64::MIN).version().unwrap().as_str(), "-9223372036854775808");
    }

    #[test]
    fn only_the_same_token_passes_the_check() {
        let stamp = Stamp(1_765_612_345_678_901);
        assert!(stamp.check(None).is_ok());
        let same = RecordVersion::new("1765612345678901").unwrap();
        assert!(stamp.check(Some(&same)).is_ok());
        for other in ["1765612345678900", "01765612345678901", "abc"] {
            let other = RecordVersion::new(other).unwrap();
            let checked = stamp.check(Some(&other));
            assert!(matches!(checked, Err(RecordError::PreconditionFailed)), "{other:?}");
        }
    }

    #[test]
    fn the_expression_reads_modified_at_in_microseconds() {
        assert_eq!(version_expr("r"), "(extract(epoch FROM r.\"modified_at\") * 1000000)::bigint");
        assert_eq!(version_expr(""), "(extract(epoch FROM \"modified_at\") * 1000000)::bigint");
    }
}
