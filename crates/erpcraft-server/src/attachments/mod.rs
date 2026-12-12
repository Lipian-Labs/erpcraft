// SPDX-License-Identifier: AGPL-3.0-only
//! Attachments (#45, #65): files attached to records, through erpcraft-files, which checks
//! uploads, stores their content (a shared folder or S3) and owns the attachment rows.
//!
//! - `GET`, `POST <record path>/attachments` list and upload (`read.rs`, `upload.rs`);
//!   `GET /api/v1/files/{id}` reads a file's metadata, `GET .../content` downloads it
//!   (`read.rs`, `download.rs`), `DELETE /api/v1/files/{id}` deletes it (`remove.rs`). The paths
//!   come from the route table (`paths.rs`); the routes are mounted in `routes.rs`.
//! - Uploads and deletes are writes, run as the record writes are (`write.rs`): an idempotency
//!   key, one `SERIALIZABLE` transaction holding the claim, erpcraft-files with the same
//!   transaction, the stored response, retried on a serialization failure, replayed on a retry.
//! - A refusal never tells the caller about a record or file they may not read (`refusal.rs`).
//! - The content no row needs any more is swept after deletes, by one task at a time
//!   (`sweep.rs`, its single-flight state in `flight.rs`), and by the clean-up job.
//! - The service and its content store come from the configuration (`service.rs`); with no
//!   store, every route answers `503 ATTACHMENTS_NOT_CONFIGURED` (`context.rs`).

mod context;
mod download;
mod flight;
mod paths;
mod read;
mod refusal;
mod remove;
mod routes;
mod service;
mod sweep;
mod upload;
mod write;

pub(crate) use routes::attachment_routes;
pub(crate) use service::{Attachments, attachment_service, open_content_store};
pub(crate) use sweep::{DetachedSweeps, sweep_after_write, sweep_now, sweep_on_schedule};
