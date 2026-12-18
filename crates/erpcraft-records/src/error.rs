// SPDX-License-Identifier: AGPL-3.0-only
//! [`RecordError`]: every way an operation on a record can fail, as one type for the crate.
//!
//! Messages a client may see ([`RecordError::Conflict`], [`RecordError::NotAllowedHere`], the
//! details of [`RecordError::Invalid`]) name fields and record types only: never a value, never
//! SQL. The causes underneath ([`RecordError::Database`], [`RecordError::Audit`], the source of
//! [`RecordError::RefusedByDatabase`]) are for the log.

use erpcraft_api::ErrorDetail;
use erpcraft_audit::AuditLogError;
use erpcraft_core::permissions::Refusal;
use erpcraft_meta::MetaError;
use erpcraft_permissions::PermissionError;
use thiserror::Error;

use crate::filter::BadFilter;

/// Postgres's SQLSTATE for a serialization failure: the transaction may be retried.
const SERIALIZATION_FAILURE: &str = "40001";

/// Postgres's SQLSTATE for a deadlock: the transaction may be retried.
const DEADLOCK_DETECTED: &str = "40P01";

/// Every failure of an operation on a record.
#[derive(Debug, Error)]
pub enum RecordError {
    /// The schema has no such record type, or it is a child record type (its rows travel inside
    /// their parent).
    #[error("unknown record type `{0}`")]
    UnknownRecordType(String),
    /// The caller's tenant has no such record.
    #[error("no such record")]
    NotFound,
    /// The permission check said no; the [`Refusal`] says why, for the log. Show it as the
    /// permission crate advises (alike with [`RecordError::NotFound`] where names must not leak).
    #[error("not permitted")]
    Refused(Refusal),
    /// The body's values are refused; each detail names a field (`table[index].field` inside a
    /// child row, the index counted from 0 as in the body's array). May be empty when the
    /// database refused the record by a rule tied to no one field.
    #[error("the record's values are refused")]
    Invalid(Vec<ErrorDetail>),
    /// The change collides with what is stored: a value another record holds in a unique field,
    /// a record still linked to, a rule of the record type that keeps it. The text is safe to
    /// show and names the field when one is known.
    #[error("{0}")]
    Conflict(String),
    /// The write stated the version it expected and the record has another one: it changed
    /// since the caller read it. Nothing was changed; the caller reads it again. Checked only
    /// once the permission checks have passed, so it never tells about a record the caller may
    /// not write.
    #[error("the record changed since it was read")]
    PreconditionFailed,
    /// The list cursor is not one this crate wrote.
    #[error("the cursor is not valid")]
    BadCursor,
    /// A list's field filters are refused, before anything was read; the [`BadFilter`] says
    /// why, in words safe to show (`BadFilter::message`).
    #[error("the list's filters are refused")]
    BadFilter(BadFilter),
    /// A page was asked for with no records or more than `erpcraft_api::MAX_LIMIT`.
    #[error("a page holds from 1 to {max} records", max = erpcraft_api::MAX_LIMIT)]
    InvalidLimit(u32),
    /// The operation does not apply to this record type, or not through the generic record
    /// operations; the text says why and is safe to show.
    #[error("{0}")]
    NotAllowedHere(&'static str),
    /// The database failed.
    #[error("database error")]
    Database(#[source] sqlx::Error),
    /// The schema refused a lookup (an identifier, a field).
    #[error("schema error")]
    Schema(#[from] MetaError),
    /// The permission check failed for another reason than a refusal or a missing record (a row
    /// filter naming a field the record type lacks: a bad build).
    #[error("permission check failed")]
    Permission(#[source] PermissionError),
    /// The audit row could not be written (the caller's transaction must roll back).
    #[error("audit log error")]
    Audit(#[source] AuditLogError),
    /// The database refused the write by a constraint, and `refusal` is what a client is told: a
    /// [`RecordError::Conflict`] or a [`RecordError::Invalid`]. `cause` is the database's error
    /// (its SQLSTATE, table and constraint), kept as the source for the log. Match on
    /// [`RecordError::for_client`] to treat this like the error it wraps.
    #[error("{refusal}")]
    RefusedByDatabase {
        /// What the client is told: always `Conflict` or `Invalid`.
        refusal: Box<RecordError>,
        /// The database's own error.
        #[source]
        cause: sqlx::Error,
    },
}

impl RecordError {
    /// The error a client is told about: the refusal a [`RecordError::RefusedByDatabase`] wraps,
    /// or this error itself.
    pub fn for_client(&self) -> &RecordError {
        match self {
            Self::RefusedByDatabase { refusal, .. } => refusal,
            other => other,
        }
    }

    /// `true` when the database refused the transaction as a serialization failure or a
    /// deadlock (SQLSTATE `40001` or `40P01`): the caller rolls back and may run the whole
    /// transaction again.
    pub fn is_serialization_failure(&self) -> bool {
        let source = match self {
            Self::Database(error) => error,
            Self::Audit(AuditLogError::Database(error)) => error,
            Self::Permission(PermissionError::Database(error)) => error,
            _ => return false,
        };
        sqlstate(source)
            .is_some_and(|code| code == SERIALIZATION_FAILURE || code == DEADLOCK_DETECTED)
    }
}

impl From<sqlx::Error> for RecordError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl From<PermissionError> for RecordError {
    fn from(error: PermissionError) -> Self {
        match error {
            PermissionError::Refused(refusal) => Self::Refused(refusal),
            PermissionError::NotFound => Self::NotFound,
            PermissionError::Schema(meta) => Self::Schema(meta),
            PermissionError::Database(database) => Self::Database(database),
            other @ PermissionError::UnknownField { .. } => Self::Permission(other),
        }
    }
}

impl From<AuditLogError> for RecordError {
    fn from(error: AuditLogError) -> Self {
        Self::Audit(error)
    }
}

/// The SQLSTATE of a database error, if `error` is one.
pub(crate) fn sqlstate(error: &sqlx::Error) -> Option<String> {
    error.as_database_error().and_then(|database| database.code()).map(|code| code.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_database_failures_can_be_retried() {
        assert!(!RecordError::NotFound.is_serialization_failure());
        assert!(!RecordError::Database(sqlx::Error::RowNotFound).is_serialization_failure());
        assert!(!RecordError::Conflict("taken".to_owned()).is_serialization_failure());
        assert!(!RecordError::PreconditionFailed.is_serialization_failure());
    }

    #[test]
    fn a_refusal_and_a_missing_record_keep_their_meaning() {
        let refused = RecordError::from(PermissionError::Refused(Refusal::NoRule));
        assert!(matches!(refused, RecordError::Refused(Refusal::NoRule)));
        assert!(matches!(RecordError::from(PermissionError::NotFound), RecordError::NotFound));
    }

    #[test]
    fn a_database_refusal_keeps_its_cause_and_reads_as_its_refusal() {
        use std::error::Error as _;

        let refused = RecordError::RefusedByDatabase {
            refusal: Box::new(RecordError::Conflict("`abbr` is taken.".to_owned())),
            cause: sqlx::Error::RowNotFound,
        };
        let told = refused.for_client();
        assert!(matches!(told, RecordError::Conflict(text) if text.contains("abbr")));
        assert!(refused.source().is_some());
        assert_eq!(refused.to_string(), "`abbr` is taken.");
        assert!(matches!(RecordError::NotFound.for_client(), RecordError::NotFound));
    }
}
