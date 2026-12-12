// SPDX-License-Identifier: AGPL-3.0-only
//! `DELETE /api/v1/files/{id}`: deletes a file through erpcraft-files' `AttachmentService::delete`,
//! which needs Write on the record the file is attached to. Answers `204 No Content`. The row
//! goes in the write's transaction; its content is queued for the sweep by the database, and
//! swept once the transaction commits (`super::write`, `super::sweep`) if no other row of the
//! tenant has it. A file the caller may not read (nor its record), or another tenant's, is
//! missing; one they may read but not delete is 403 (`super::refusal`). The body is ignored, and
//! the idempotency hash covers the method and the path.

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::response::Response;
use erpcraft_auth::Principal;
use erpcraft_files::FileError;
use sqlx::{Postgres, Transaction};

use super::context::{FileContext, attachments, file_id};
use super::refusal::{delete_refusal, failure};
use super::write::{Change, Plan, no_content, respond};
use crate::app::AppState;
use crate::idempotency::{IdempotencyKey, Reply, request_hash};
use crate::respond::ServerError;

/// `DELETE` on a file.
pub(crate) async fn delete(
    State(state): State<AppState>,
    context: FileContext,
    id: Result<Path<i64>, PathRejection>,
) -> Response {
    let plan = prepare(&state, &context, id);
    respond(&state, &context, plan).await
}

/// Checks what can be checked before any transaction.
fn prepare(
    state: &AppState,
    context: &FileContext,
    id: Result<Path<i64>, PathRejection>,
) -> Result<Plan, ServerError> {
    attachments(state)?;
    let key = IdempotencyKey::from_headers(&context.headers)?;
    let id = file_id(id)?;
    let hash = request_hash(context.method.as_str(), &context.path, &[]);
    Ok(Plan { key, hash, change: Change::Delete { id } })
}

/// Deletes file `id`, as `principal`, in the write's transaction.
pub(crate) async fn delete_file(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (principal, id): (Principal, i64),
) -> Result<Reply, ServerError> {
    let files = attachments(state)?;
    match files.delete(tx, (principal, id)).await {
        Ok(_) => Ok(no_content()),
        Err(FileError::Refused(refusal)) => {
            Err(delete_refusal(files, tx, (principal, id, refusal)).await)
        }
        Err(other) => Err(failure(other)),
    }
}
