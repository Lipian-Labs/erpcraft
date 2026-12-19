// SPDX-License-Identifier: AGPL-3.0-only
//! What can go wrong, as one error type for the crate.
//!
//! No message holds a field's value: the diff's errors name record types and fields only, and a
//! refused history read says no more than the permission check does
//! ([`erpcraft_permissions::PermissionError`]: the server should show a refusal and "not found"
//! alike).

use erpcraft_core::audit::AuditError;
use erpcraft_permissions::PermissionError;
use thiserror::Error;

/// Every failure of writing or reading the audit log.
#[derive(Debug, Error)]
pub enum AuditLogError {
    /// The diff could not be made (an unknown record type, rows that are not rows).
    #[error(transparent)]
    Diff(#[from] AuditError),
    /// The principal may not read the record, or there is no such record in the tenant.
    #[error(transparent)]
    Permission(#[from] PermissionError),
    /// A system actor's name is not a lower snake case word of at most 63 characters.
    #[error("a system actor is named by a lower snake case word of at most 63 characters")]
    InvalidSystemActor,
    /// An entry names an agent key but no user: an agent acts as its key's user, never as ERPCraft
    /// itself or an operator.
    #[error("only a user's change can have come through an agent key")]
    AgentWithoutUser,
    /// A page asked for no rows or more than [`crate::MAX_LIMIT`].
    #[error("a page holds from 1 to {max} rows", max = crate::MAX_LIMIT)]
    InvalidLimit,
    /// A page's cursor is not a row of the user whose activity is read, in the reader's tenant:
    /// not one a page of that activity gave.
    #[error("the cursor is not a row of this user's activity")]
    InvalidCursor,
    /// A stored row breaks the table's own rules (`column` says where); only someone acting
    /// outside the application could have written it.
    #[error("an audit row holds an unreadable {column}")]
    Corrupt {
        /// The column.
        column: &'static str,
    },
    /// The changes could not be written as JSON, or read back.
    #[error("audit changes are not valid JSON")]
    Json(#[from] serde_json::Error),
    /// The database failed.
    #[error("database error")]
    Database(#[from] sqlx::Error),
}
