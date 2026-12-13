// SPDX-License-Identifier: AGPL-3.0-only
//! A stored record's version: its row's `modified_at` as whole microseconds since the Unix
//! epoch, read in the statement that reads the row, bound to the record it belongs to
//! ([`Stamp`]), and given to callers as the opaque `erpcraft_api::RecordVersion`. A standalone
//! record's token is `<id>.<micros>`, a single record type's `<micros>`, both in decimal.
//!
//! The id is in the token because a name does not identify a record over time: a record renamed
//! away and another created under its old name in one transaction share that transaction's
//! `now()`, so a version of microseconds alone, stated on a write by name, would pass for the
//! other record. With the id in it, a version names one record only. A token that is not this
//! record's (another id, or not in the form the record type uses) is a stale version like any
//! other: it cannot be this record's, so the write is refused as `PreconditionFailed`.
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

/// A stored row's version as read from the database: microseconds since the epoch, and the id
/// of the standalone record whose row it is (`None` for a single record type's row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// The standalone record's id; `None` for a single record type.
    pub(crate) owner: Option<i64>,
    /// The row's `modified_at` in microseconds since the epoch.
    pub(crate) micros: i64,
}

impl Stamp {
    /// The version of standalone record `id`'s row, `micros`.
    pub(crate) fn of_record(id: i64, micros: i64) -> Self {
        Self { owner: Some(id), micros }
    }

    /// The version of a single record type's row, `micros`.
    pub(crate) fn of_single(micros: i64) -> Self {
        Self { owner: None, micros }
    }

    /// The token: `<id>.<micros>` for a standalone record, `<micros>` for a single one.
    fn token(self) -> String {
        match self.owner {
            Some(id) => format!("{id}.{}", self.micros),
            None => self.micros.to_string(),
        }
    }

    /// The version a caller is given.
    ///
    /// # Errors
    /// [`RecordError::Database`] with a decode error if the token is not a version token,
    /// which two numbers and a `.` never fail to be (at most 41 bytes of digits, `-` and `.`).
    pub(crate) fn version(self) -> Result<RecordVersion, RecordError> {
        RecordVersion::new(&self.token()).ok_or_else(|| {
            RecordError::Database(sqlx::Error::Decode(Box::new(UnreadableVersion(self))))
        })
    }

    /// `Ok` when no version is expected or `expected` is this one. Tokens are written in one
    /// canonical form, so comparing them as text is comparing the id and the microseconds: a
    /// token with another id, or one that is not in this record type's form (a single record's
    /// for a standalone one, leading zeros, anything else), is not this version.
    ///
    /// # Errors
    /// [`RecordError::PreconditionFailed`] when `expected` is not this record's version.
    pub(crate) fn check(self, expected: Option<&RecordVersion>) -> Result<(), RecordError> {
        match expected {
            Some(expected) if expected.as_str() != self.token() => {
                Err(RecordError::PreconditionFailed)
            }
            _ => Ok(()),
        }
    }
}

/// A stored `modified_at` that could not be written as a version token.
#[derive(Debug)]
struct UnreadableVersion(Stamp);

impl fmt::Display for UnreadableVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the stored version {} is not a version token", self.0.token())
    }
}

impl Error for UnreadableVersion {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standalone_records_token_is_its_id_and_microseconds() {
        let version = Stamp::of_record(42, 1_765_612_345_678_901).version().unwrap();
        assert_eq!(version.as_str(), "42.1765612345678901");
        let lowest = Stamp::of_record(i64::MIN, i64::MIN).version().unwrap();
        assert_eq!(lowest.as_str(), "-9223372036854775808.-9223372036854775808");
    }

    #[test]
    fn a_single_records_token_is_its_microseconds() {
        let version = Stamp::of_single(1_765_612_345_678_901).version().unwrap();
        assert_eq!(version.as_str(), "1765612345678901");
        assert_eq!(Stamp::of_single(i64::MIN).version().unwrap().as_str(), "-9223372036854775808");
    }

    #[test]
    fn only_this_records_token_passes_the_check() {
        let stamp = Stamp::of_record(42, 1_765_612_345_678_901);
        assert!(stamp.check(None).is_ok());
        let same = RecordVersion::new("42.1765612345678901").unwrap();
        assert!(stamp.check(Some(&same)).is_ok());
        // Another record's version at the same instant, the bare microseconds, an older one,
        // padded numbers and a token of no form at all.
        let others = [
            "43.1765612345678901",
            "1765612345678901",
            "42.1765612345678900",
            "042.1765612345678901",
            "42.01765612345678901",
            "abc",
        ];
        for other in others {
            let other = RecordVersion::new(other).unwrap();
            let checked = stamp.check(Some(&other));
            assert!(matches!(checked, Err(RecordError::PreconditionFailed)), "{other:?}");
        }
    }

    #[test]
    fn a_single_record_refuses_a_standalone_form() {
        let stamp = Stamp::of_single(1_765_612_345_678_901);
        let same = RecordVersion::new("1765612345678901").unwrap();
        assert!(stamp.check(Some(&same)).is_ok());
        let standalone = RecordVersion::new("1.1765612345678901").unwrap();
        let checked = stamp.check(Some(&standalone));
        assert!(matches!(checked, Err(RecordError::PreconditionFailed)));
    }

    #[test]
    fn the_expression_reads_modified_at_in_microseconds() {
        assert_eq!(version_expr("r"), "(extract(epoch FROM r.\"modified_at\") * 1000000)::bigint");
        assert_eq!(version_expr(""), "(extract(epoch FROM \"modified_at\") * 1000000)::bigint");
    }
}
