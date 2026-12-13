// SPDX-License-Identifier: AGPL-3.0-only
//! `POST <record path>/attachments?file_name=…`: attaches a file to the record, through
//! erpcraft-files' `AttachmentService::upload`. The body is the file's raw bytes; its kind is
//! decided by erpcraft-files from the name and the content, never from `Content-Type`. Answers
//! `201 Created` with `Location: /api/v1/files/{id}` and the file's metadata.
//!
//! - **Before any transaction**: the store is configured (`503 ATTACHMENTS_NOT_CONFIGURED`
//!   otherwise), the idempotency key, the record path, the query, and the body, which the route's
//!   body limit (the configured largest upload) refuses with `413 PAYLOAD_TOO_LARGE` before it is
//!   read in full. Then erpcraft-files' checks (name, size, kind, content; on a blocking thread),
//!   so a refused file is `422` with the check's message before a key is claimed. They also give
//!   the body's SHA-256, which the request hash covers with the method, the path and the query.
//! - **In the write's transaction**: the record's id (a name resolved through the record store,
//!   so a record the caller may not read is missing), then the upload in erpcraft-files'
//!   crash-safe order: it checks again, asks for Write on the record, writes the row on this
//!   transaction and stores the content before the commit, so a crash leaves at worst content no
//!   row names, never a row without content.
//! - A refusal reads as a missing record when the caller may not read the record, and stays 403
//!   when they may (`super::refusal`).

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use erpcraft_api::UploadQuery;
use erpcraft_auth::Principal;
use erpcraft_files::checks::{CheckedFile, check_upload};
use erpcraft_files::{FileError, RecordRef, Upload};
use sqlx::{Postgres, Transaction};

use super::context::{FileContext, RecordPath, attachments, record_id, record_path};
use super::download::wire;
use super::paths::file_location;
use super::refusal::upload_failure;
use super::service::Attachments;
use super::write::{Change, Plan, respond};
use crate::app::AppState;
use crate::idempotency::{IdempotencyKey, Reply, request_hash};
use crate::respond::ServerError;

/// The text of a query that does not name the file.
const NOT_AN_UPLOAD_QUERY: &str =
    "The query must give file_name: the file's name, percent-encoded, with its extension.";

/// An upload, checked and ready to run.
pub(crate) struct UploadPlan {
    /// The record the file is attached to, as the path names it.
    record: RecordPath,
    /// The file's name, as the query gives it.
    file_name: String,
    /// The file's bytes.
    content: Bytes,
}

/// What an upload request carries besides its context.
type UploadParts = (
    Result<Path<HashMap<String, String>>, PathRejection>,
    Result<Query<UploadQuery>, QueryRejection>,
    Result<Bytes, BytesRejection>,
);

/// `POST` on a record's attachments.
pub(crate) async fn post_upload(
    State(state): State<AppState>,
    context: FileContext,
    params: Result<Path<HashMap<String, String>>, PathRejection>,
    query: Result<Query<UploadQuery>, QueryRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let plan = prepare(&state, &context, (params, query, body)).await;
    respond(&state, &context, plan).await
}

/// Checks what can be checked before any transaction, the file among it.
async fn prepare(
    state: &AppState,
    context: &FileContext,
    (params, query, body): UploadParts,
) -> Result<Plan, ServerError> {
    let files = attachments(state)?;
    let key = IdempotencyKey::from_headers(&context.headers)?;
    let record = record_path(state, context, params)?;
    let Query(UploadQuery { file_name }) =
        query.map_err(|source| ServerError::malformed(NOT_AN_UPLOAD_QUERY, source))?;
    let content = body.map_err(ServerError::BodyRejected)?;
    let checked = check(files, (&file_name, &content)).await?;
    let digest = checked.digest.as_str().as_bytes();
    let hash = request_hash(context.method.as_str(), &context.path, digest);
    Ok(Plan { key, hash, change: Change::Upload(UploadPlan { record, file_name, content }) })
}

/// erpcraft-files' checks of the upload, on a blocking thread (they hash and sniff the whole
/// file).
async fn check(
    files: &Attachments,
    (file_name, content): (&str, &Bytes),
) -> Result<CheckedFile, ServerError> {
    let (name, bytes, limits) = (file_name.to_owned(), content.clone(), files.limits().clone());
    let checked = tokio::task::spawn_blocking(move || check_upload(&name, &bytes, &limits))
        .await
        .map_err(|error| ServerError::Files(FileError::Task(error)))?;
    checked.map_err(|error| ServerError::Files(FileError::Rejected(error)))
}

/// Attaches `plan`'s file, as `principal`, in the write's transaction.
pub(crate) async fn upload_file(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (principal, plan): (Principal, &UploadPlan),
) -> Result<Reply, ServerError> {
    let files = attachments(state)?;
    let id = record_id(state, tx, (principal, &plan.record)).await?;
    let record = RecordRef { record_type: &plan.record.target.record_type, id };
    let upload = Upload {
        principal,
        record,
        file_name: &plan.file_name,
        content: plan.content.clone(),
        is_private: true,
    };
    let attachment = match files.upload(tx, upload).await {
        Ok(attachment) => attachment,
        Err(error) => return Err(upload_failure(state, tx, (principal, record, error)).await),
    };
    let data = serde_json::to_value(wire(&attachment)).map_err(|source| {
        ServerError::StoredJson { what: "an attachment could not be written as JSON", source }
    })?;
    let location = Some(file_location(attachment.id));
    Ok(Reply { status: StatusCode::CREATED, data: Some(data), location, etag: None })
}
