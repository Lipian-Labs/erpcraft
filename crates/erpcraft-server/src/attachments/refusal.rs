// SPDX-License-Identifier: AGPL-3.0-only
//! What the client is told when erpcraft-files refuses, so that no answer tells the caller about
//! a record or a file they may not read, as the record routes answer (`crate::records`,
//! `refusal.rs`):
//!
//! - a read (a record's list, a file's metadata or content) refused is answered exactly as a
//!   missing record (404 `NOT_FOUND`), and another tenant's file is not found either;
//! - a write (an upload, a delete) refused to a caller who may not read the record either is
//!   answered the same; refused to one who may read it, it stays a refusal (403 `FORBIDDEN`),
//!   since they already know it exists. Whether they may read is asked on the write's own
//!   connection, in its transaction, so nothing can change between the two answers.
//!
//! The refusal itself goes to the log only, as the source of the hidden error.

use erpcraft_auth::Principal;
use erpcraft_core::permissions::Refusal;
use erpcraft_files::{FileError, RecordRef};
use erpcraft_meta::PermissionType;
use erpcraft_permissions::{PermissionError, RecordKey, Request, Subject, authorize};
use erpcraft_records::RecordError;
use sqlx::PgConnection;

use super::service::Attachments;
use crate::app::AppState;
use crate::respond::ServerError;

/// A read's failure: a refusal or a missing file or record reads as a missing record.
pub(crate) fn read_failure(error: FileError) -> ServerError {
    match error {
        FileError::Refused(refusal) => hidden(refusal),
        other => failure(other),
    }
}

/// A failure that is not a refusal: a missing file or record as a missing record, the rest as
/// the attachment service's error.
pub(crate) fn failure(error: FileError) -> ServerError {
    match error {
        FileError::NotFound => ServerError::Records(RecordError::NotFound),
        other => ServerError::Files(other),
    }
}

/// An upload's failure on `record`: a refusal is 403 when the caller may read the record, and
/// reads as a missing record when they may not.
pub(crate) async fn upload_failure(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, record, error): (Principal, RecordRef<'_>, FileError),
) -> ServerError {
    let FileError::Refused(refusal) = error else {
        return failure(error);
    };
    let subject = Subject::Stored(RecordKey::Id(record.id));
    let operation = PermissionType::Read;
    let request = Request { principal, record_type: record.record_type, operation, subject };
    match authorize(conn, state.records().schema(), &request).await {
        Ok(()) => ServerError::Records(RecordError::Refused(refusal)),
        Err(PermissionError::Refused(_) | PermissionError::NotFound) => hidden(refusal),
        Err(other) => ServerError::Records(RecordError::from(other)),
    }
}

/// A delete's refusal of file `id`: 403 when the caller may read the file (and so its record),
/// read as a missing record when they may not.
pub(crate) async fn delete_refusal(
    files: &Attachments,
    conn: &mut PgConnection,
    (principal, id, refusal): (Principal, i64, Refusal),
) -> ServerError {
    match files.get(conn, (principal, id)).await {
        Ok(_) => ServerError::Records(RecordError::Refused(refusal)),
        Err(FileError::Refused(_) | FileError::NotFound) => hidden(refusal),
        Err(other) => ServerError::Files(other),
    }
}

/// `refusal`, answered as a missing record.
fn hidden(refusal: Refusal) -> ServerError {
    ServerError::Hidden(RecordError::Refused(refusal))
}

#[cfg(test)]
mod tests {
    use erpcraft_api::ErrorCode;

    use super::*;
    use crate::respond::api_error;

    #[test]
    fn a_refused_or_missing_read_reads_like_a_missing_record() {
        let missing = api_error(&ServerError::Records(RecordError::NotFound));
        for error in [FileError::Refused(Refusal::NoRule), FileError::NotFound] {
            assert_eq!(api_error(&read_failure(error)), missing);
        }
        let corrupt = api_error(&read_failure(FileError::ContentCorrupt));
        assert_eq!(corrupt.code, ErrorCode::Internal);
    }
}
