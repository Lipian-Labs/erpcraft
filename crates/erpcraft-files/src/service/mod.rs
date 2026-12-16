// SPDX-License-Identifier: AGPL-3.0-only
//! [`AttachmentService`]: upload, download, list and delete attachments, and sweep content no row
//! needs any more. The API server (#65) calls it; it has no routes.
//!
//! Its methods live with their subject (`upload`, `read` for download and list, `remove` for
//! delete, `sweep` for the sweep); this file holds the types they share. Who may do what is
//! decided on the record the file belongs to, through `erpcraft-permissions`: write to upload or
//! delete (as Frappe's `has_permission` for File asks write of the attached document), read to
//! download or list. The attachment record type's own rules govern only the generic record API.
//!
//! Upload, download, list and delete run on the caller's connection, inside a transaction that
//! has set the principal's tenant (`erpcraft_auth::set_tenant`): under row-level security (#21)
//! nothing of a tenant is seen otherwise. The sweep, which works across tenants, takes the pool and
//! sets each content's tenant itself.

mod read;
mod remove;
mod row;
mod sweep;
mod upload;

use bytes::Bytes;
use erpcraft_auth::{Principal, TenantId};
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{RecordKey, Request, Subject, authorize};
use sqlx::PgConnection;

use crate::checks::UploadLimits;
use crate::digest::{ContentKey, Sha256Digest};
use crate::error::FileError;
use crate::store::ContentStore;

pub use sweep::SweepReport;

/// The attachment service over one content store, for every tenant.
#[derive(Debug)]
pub struct AttachmentService<S> {
    store: S,
    schema: Schema,
    limits: UploadLimits,
}

impl<S: ContentStore> AttachmentService<S> {
    /// A service storing content in `store`, deciding permissions with `schema` (the platform's
    /// record types and the modules'), and checking uploads against `limits`.
    pub fn new(store: S, schema: Schema, limits: UploadLimits) -> Self {
        Self { store, schema, limits }
    }

    /// The content store.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// The upload limits.
    pub fn limits(&self) -> &UploadLimits {
        &self.limits
    }
}

/// One record, by record type and id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordRef<'a> {
    /// The record type's name (`company`).
    pub record_type: &'a str,
    /// The record's id.
    pub id: i64,
}

/// A file to attach.
#[derive(Debug, Clone)]
pub struct Upload<'a> {
    /// Who uploads it.
    pub principal: Principal,
    /// The record it is attached to.
    pub record: RecordRef<'a>,
    /// The name the user gave it.
    pub file_name: &'a str,
    /// Its content.
    pub content: Bytes,
    /// Private (the default to pass): no different yet, because nothing is public (#64 leaves
    /// public links out); every download checks the record.
    pub is_private: bool,
}

/// A stored attachment, as its row holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// Its id within the tenant.
    pub id: i64,
    /// Its name (a random UUID).
    pub name: String,
    /// The tenant.
    pub tenant: TenantId,
    /// The record type of the record it is attached to.
    pub record_type: String,
    /// The id of that record.
    pub record_id: i64,
    /// The file name the user gave.
    pub file_name: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its media type, as checked.
    pub content_type: String,
    /// The SHA-256 of its content.
    pub digest: Sha256Digest,
    /// Whether it is private.
    pub is_private: bool,
}

impl Attachment {
    /// The record it is attached to.
    pub fn record(&self) -> RecordRef<'_> {
        RecordRef { record_type: &self.record_type, id: self.record_id }
    }

    /// Where its content is stored.
    pub fn content_key(&self) -> ContentKey {
        ContentKey::new(self.tenant, self.digest.clone())
    }
}

/// A downloaded attachment: its row and its content, checked against the row's digest.
#[derive(Debug, Clone)]
pub struct Download {
    /// The attachment.
    pub attachment: Attachment,
    /// Its content.
    pub content: Bytes,
}

/// Asks `erpcraft-permissions` whether `principal` may do `operation` to `record`.
async fn authorize_on_record(
    conn: &mut PgConnection,
    schema: &Schema,
    (principal, record, operation): (Principal, RecordRef<'_>, PermissionType),
) -> Result<(), FileError> {
    let subject = Subject::Stored(RecordKey::Id(record.id));
    let request = Request { principal, record_type: record.record_type, operation, subject };
    authorize(conn, schema, &request).await.map_err(FileError::from)
}

/// Runs `work` (hashing, sniffing) on tokio's blocking threads.
async fn run_blocking<T, F>(work: F) -> Result<T, FileError>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(work).await.map_err(FileError::Task)
}
