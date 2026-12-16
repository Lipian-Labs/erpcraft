// SPDX-License-Identifier: AGPL-3.0-only
//! The reading attachment routes, each in one read-only transaction (one snapshot), through
//! erpcraft-files, which asks for read on the record the files belong to:
//!
//! - `GET <record path>/attachments`: the record's files, oldest first (`list`);
//! - `GET /api/v1/files/{id}`: one file's metadata (`get`);
//! - `GET /api/v1/files/{id}/content`: its bytes (`get`, then, with the transaction over and
//!   its connection given back, `content`, which checks them against the row's size and SHA-256
//!   first), as a download (`super::download`).
//!
//! A record or file the caller may not read, and another tenant's, is answered as a missing
//! record (`super::refusal`).

use std::collections::HashMap;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use erpcraft_api::AttachmentInfo;
use erpcraft_files::RecordRef;

use super::context::{FileContext, attachments, file_id, record_id, record_path};
use super::download::{content_response, wire};
use super::refusal::read_failure;
use crate::app::AppState;
use crate::db::begin_read_only;
use crate::respond::{ServerError, error_response, ok_response};

/// The status of every successful read.
const READ_STATUS: StatusCode = StatusCode::OK;

/// `GET` on a record's attachments.
pub(crate) async fn list(
    State(state): State<AppState>,
    context: FileContext,
    params: Result<Path<HashMap<String, String>>, PathRejection>,
) -> Response {
    answer(&context, list_files(&state, &context, params).await)
}

/// `GET` on a file: its metadata.
pub(crate) async fn metadata(
    State(state): State<AppState>,
    context: FileContext,
    id: Result<Path<i64>, PathRejection>,
) -> Response {
    answer(&context, read_metadata(&state, &context, id).await)
}

/// `GET` on a file's content.
pub(crate) async fn content(
    State(state): State<AppState>,
    context: FileContext,
    id: Result<Path<i64>, PathRejection>,
) -> Response {
    answer(&context, download(&state, &context, id).await)
}

/// The response, or the error's.
fn answer(context: &FileContext, outcome: Result<Response, ServerError>) -> Response {
    outcome.unwrap_or_else(|error| error_response(&error, &context.request_id))
}

async fn list_files(
    state: &AppState,
    context: &FileContext,
    params: Result<Path<HashMap<String, String>>, PathRejection>,
) -> Result<Response, ServerError> {
    let files = attachments(state)?;
    let record = record_path(state, context, params)?;
    let mut tx = begin_read_only(state.pool(), context.principal.tenant_id)
        .await
        .map_err(ServerError::Database)?;
    let id = record_id(state, &mut tx, (context.principal, &record)).await?;
    let on = RecordRef { record_type: &record.target.record_type, id };
    let found = files.list(&mut tx, (context.principal, on)).await.map_err(read_failure)?;
    tx.commit().await.map_err(ServerError::Database)?;
    let infos: Vec<AttachmentInfo> = found.iter().map(wire).collect();
    Ok(ok_response(READ_STATUS, infos, &context.request_id))
}

async fn read_metadata(
    state: &AppState,
    context: &FileContext,
    id: Result<Path<i64>, PathRejection>,
) -> Result<Response, ServerError> {
    let files = attachments(state)?;
    let id = file_id(id)?;
    let mut tx = begin_read_only(state.pool(), context.principal.tenant_id)
        .await
        .map_err(ServerError::Database)?;
    let attachment = files.get(&mut tx, (context.principal, id)).await.map_err(read_failure)?;
    tx.commit().await.map_err(ServerError::Database)?;
    Ok(ok_response(READ_STATUS, wire(&attachment), &context.request_id))
}

async fn download(
    state: &AppState,
    context: &FileContext,
    id: Result<Path<i64>, PathRejection>,
) -> Result<Response, ServerError> {
    let files = attachments(state)?;
    let id = file_id(id)?;
    let mut tx = begin_read_only(state.pool(), context.principal.tenant_id)
        .await
        .map_err(ServerError::Database)?;
    let attachment = files.get(&mut tx, (context.principal, id)).await.map_err(read_failure)?;
    // The connection goes back before the store is asked: a slow store must not hold one.
    tx.commit().await.map_err(ServerError::Database)?;
    let file = files.content(attachment).await.map_err(read_failure)?;
    Ok(content_response(file))
}
