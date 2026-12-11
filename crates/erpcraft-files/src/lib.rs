// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's attachments (#64): files attached to records, a library the API server (#65)
//! calls; it has no routes.
//!
//! - [`checks`]: what an upload must pass before anything is stored (a safe file name, a size
//!   limit, an allowed kind of file checked by name and by content), each refusal its own error.
//! - [`ContentStore`]: content storage keyed by tenant and SHA-256 ([`ContentKey`]), never by the
//!   file name, with a local-folder and an S3-compatible back end ([`ObjectContentStore`]). File
//!   content never goes into Postgres, and the store must be one every server reaches.
//! - [`AttachmentService`]: upload (checks, then the row on the caller's transaction, then the
//!   content), download and list (only for a user who may read the record), delete (only for a
//!   user who may write it), and the sweep that removes content no row of its tenant needs.
//!
//! The `attachment` table, the triggers that tie a row to its record and the sweep queue are in
//! `erpcraft-db`'s `migrations/20261215100000_attachments.sql`, and the Postgres tests in
//! `erpcraft-db`'s `tests/attachments.rs`.

pub mod checks;
mod digest;
mod error;
mod service;
mod store;

pub use digest::{ContentKey, DigestError, SHA256_HEX_LENGTH, Sha256Digest};
pub use error::FileError;
pub use service::{Attachment, AttachmentService, Download, RecordRef, SweepReport, Upload};
pub use store::{ContentStore, ObjectContentStore, S3Config, S3Credentials, StorageError};
