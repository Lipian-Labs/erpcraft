// SPDX-License-Identifier: AGPL-3.0-only
//! What can go wrong, as one error type for the crate.
//!
//! [`PermissionError::Refused`] and [`PermissionError::NotFound`] are the answers a client
//! sees. The server should show them alike (both as "not found", OWASP ASVS 4.0.3, V4.2), so a
//! user restricted to one company cannot learn which names another company's records use; the
//! [`Refusal`] inside says why, for the log.

use erpcraft_core::permissions::Refusal;
use erpcraft_meta::MetaError;
use thiserror::Error;

/// Every failure of a permission check.
#[derive(Debug, Error)]
pub enum PermissionError {
    /// The user may not do this.
    #[error("not permitted")]
    Refused(Refusal),
    /// No record of the tenant has that id or name.
    #[error("not found")]
    NotFound,
    /// The record type is not in the schema, or is a child record type.
    #[error("unknown record type")]
    Schema(#[from] MetaError),
    /// A row filter names a link field the record type does not have (a bad build: both come
    /// from the same schema).
    #[error("record type `{record_type}` has no link field `{field}`")]
    UnknownField {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
    },
    /// The database failed.
    #[error("database error")]
    Database(#[from] sqlx::Error),
}

impl From<Refusal> for PermissionError {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}
