// SPDX-License-Identifier: AGPL-3.0-only
//! [`attachment_routes`]: the attachment routes, mounted beside the record routes behind the same
//! record gate (authentication, the principal's limits, and for uploads and deletes their write
//! limit). Each record path by name or by id gets `<path>/attachments` (`GET` lists, `POST`
//! uploads), with the configured largest upload as its body limit in place of the API's 1 MiB;
//! one file is `/api/v1/files/{id}` (`GET`, `DELETE`) and `/api/v1/files/{id}/content` (`GET`).
//! The routes are mounted whether or not a content store is configured: without one they answer
//! `503 ATTACHMENTS_NOT_CONFIGURED`.

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::get;

use super::paths::{content_path, file_path, record_attachment_paths};
use super::read::{content, list, metadata};
use super::remove::delete;
use super::service::upload_body_limit;
use super::upload::post_upload;
use crate::app::AppState;
use crate::config::FilesConfig;
use crate::records::RouteTable;

/// The attachment routes of `table`'s record paths, and the file routes.
pub(crate) fn attachment_routes(table: &RouteTable, files: &FilesConfig) -> Router<AppState> {
    let limit = DefaultBodyLimit::max(upload_body_limit(files));
    let records = record_attachment_paths(table).iter().fold(Router::new(), |router, path| {
        router.route(path, get(list).post(post_upload).layer(limit))
    });
    records.route(&file_path(), get(metadata).delete(delete)).route(&content_path(), get(content))
}
