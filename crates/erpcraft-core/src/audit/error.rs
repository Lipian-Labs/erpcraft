// SPDX-License-Identifier: AGPL-3.0-only
//! [`AuditError`]: why a diff could not be made. The texts name record types and fields, never a
//! value, so an error can be logged without copying a record's data into the log.

use thiserror::Error;

/// Every failure of a diff.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AuditError {
    /// The schema has no standalone record type of that name (a child record type's rows are
    /// audited with their parent).
    #[error("no standalone record type `{0}`")]
    UnknownRecordType(String),
    /// A table field's value is neither an array nor empty.
    #[error("table field `{field}` does not hold an array of rows")]
    NotRows {
        /// The table field.
        field: String,
    },
    /// A row of a table field is not an object.
    #[error("row {idx} of table field `{field}` is not an object")]
    NotARow {
        /// The table field.
        field: String,
        /// The row's position, from 1.
        idx: u32,
    },
}
