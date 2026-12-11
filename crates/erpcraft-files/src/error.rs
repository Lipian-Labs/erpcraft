// SPDX-License-Identifier: AGPL-3.0-only
//! What can go wrong, as one error type for the service.
//!
//! [`FileError::Rejected`] is a boundary refusal, whose message the user may see.
//! [`FileError::Refused`] and [`FileError::NotFound`] are kept apart as `erpcraft-permissions`
//! keeps them, and the server should show both as "not found" (OWASP ASVS 4.0.3, V4.2), so
//! nobody learns which attachments another company's records have. The rest are failures, for
//! the log; none of their messages holds file content, a path, a key or a secret.

use erpcraft_core::permissions::Refusal;
use erpcraft_permissions::PermissionError;
use thiserror::Error;

use crate::checks::CheckError;
use crate::store::StorageError;

/// Every failure of the attachment service.
#[derive(Debug, Error)]
pub enum FileError {
    /// The upload failed a check at the boundary (name, size, type or content).
    #[error(transparent)]
    Rejected(#[from] CheckError),
    /// The user may not do this to the record the file belongs to.
    #[error("not permitted")]
    Refused(Refusal),
    /// No attachment, or no record, of the tenant has that id.
    #[error("not found")]
    NotFound,
    /// The permission check failed for another reason (an unknown record type, say).
    #[error("permission check failed")]
    Permission(#[source] PermissionError),
    /// An attachment row's content is missing from the store.
    #[error("the attachment's content is missing from the file store")]
    ContentMissing,
    /// The content in the store is not what the attachment row describes.
    #[error("the attachment's stored content does not match its digest")]
    ContentCorrupt,
    /// A stored attachment row holds a value ERPCraft never writes.
    #[error("a stored attachment row is malformed: {0}")]
    MalformedRow(&'static str),
    /// The content store failed.
    #[error("file storage failed")]
    Storage(#[from] StorageError),
    /// The database failed.
    #[error("database error")]
    Database(#[from] sqlx::Error),
    /// A check or hash running on a blocking thread stopped without an answer.
    #[error("a background task stopped without an answer")]
    Task(#[source] tokio::task::JoinError),
}

impl From<PermissionError> for FileError {
    fn from(error: PermissionError) -> Self {
        match error {
            PermissionError::Refused(refusal) => Self::Refused(refusal),
            PermissionError::NotFound => Self::NotFound,
            PermissionError::Database(source) => Self::Database(source),
            other => Self::Permission(other),
        }
    }
}
