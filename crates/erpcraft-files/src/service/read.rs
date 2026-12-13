// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`AttachmentService::get`], [`AttachmentService::download`] and [`AttachmentService::list`]:
//! only for a user who may read
//! the record the files belong to (Frappe's `File.is_downloadable` and `has_permission`, which
//! ask read of the attached document). Frappe lets anyone read a file that is not private;
//! ERPCraft has no public files yet, so the record is always checked.

use erpcraft_auth::Principal;
use erpcraft_meta::PermissionType;
use sqlx::PgConnection;

use crate::digest::Sha256Digest;
use crate::error::FileError;
use crate::service::row::{attachment_from_row, load_attachment, select_attachment};
use crate::service::{
    Attachment, AttachmentService, Download, RecordRef, authorize_on_record, run_blocking,
};
use crate::store::{ContentStore, StorageError};

impl<S: ContentStore> AttachmentService<S> {
    /// The attachment `id` of the principal's tenant, without its content: its row, for a user
    /// who may read its record.
    ///
    /// # Errors
    /// [`FileError::NotFound`] if the tenant has no such attachment (another tenant's lands
    /// here), [`FileError::Refused`] if the user may not read its record, or
    /// [`FileError::Database`].
    pub async fn get(
        &self,
        conn: &mut PgConnection,
        (principal, id): (Principal, i64),
    ) -> Result<Attachment, FileError> {
        let attachment = load_attachment(conn, (principal.tenant_id, id)).await?;
        let operation = (principal, attachment.record(), PermissionType::Read);
        authorize_on_record(conn, &self.schema, operation).await?;
        Ok(attachment)
    }

    /// The attachment `id` of the principal's tenant, with its content.
    ///
    /// The content is checked against the row's size and digest before it is handed out, so a
    /// damaged or swapped file in the store is never served.
    ///
    /// # Errors
    /// [`FileError::NotFound`] if the tenant has no such attachment (another tenant's lands
    /// here), [`FileError::Refused`] if the user may not read its record,
    /// [`FileError::ContentMissing`] or [`FileError::ContentCorrupt`] if the store lost or
    /// damaged it, [`FileError::Storage`] or [`FileError::Database`].
    pub async fn download(
        &self,
        conn: &mut PgConnection,
        (principal, id): (Principal, i64),
    ) -> Result<Download, FileError> {
        let attachment = self.get(conn, (principal, id)).await?;
        self.content(attachment).await
    }

    /// The content of `attachment`, which [`get`](Self::get) gave (so the reader was allowed
    /// it), checked against the row's size and digest as [`download`](Self::download) checks it.
    ///
    /// It takes no database connection: content is named by its digest and never changes, so a
    /// caller can give its connection back before the store is asked, and a slow store then
    /// holds none (`erpcraft-server`'s download route does so).
    ///
    /// # Errors
    /// [`FileError::ContentMissing`] or [`FileError::ContentCorrupt`] if the store lost or
    /// damaged it, or [`FileError::Storage`].
    pub async fn content(&self, attachment: Attachment) -> Result<Download, FileError> {
        let content = match self.store.get(&attachment.content_key()).await {
            Ok(content) => content,
            Err(StorageError::NotFound) => return Err(FileError::ContentMissing),
            Err(other) => return Err(other.into()),
        };
        let hashed = content.clone();
        let digest = run_blocking(move || Sha256Digest::of(&hashed)).await?;
        let size_matches = u64::try_from(content.len()).is_ok_and(|size| size == attachment.size);
        if digest != attachment.digest || !size_matches {
            return Err(FileError::ContentCorrupt);
        }
        Ok(Download { attachment, content })
    }

    /// The attachments of `record`, oldest first.
    ///
    /// # Errors
    /// [`FileError::Refused`] if the user may not read the record, [`FileError::NotFound`] if
    /// the tenant has no such record, or [`FileError::Database`].
    pub async fn list(
        &self,
        conn: &mut PgConnection,
        (principal, record): (Principal, RecordRef<'_>),
    ) -> Result<Vec<Attachment>, FileError> {
        authorize_on_record(conn, &self.schema, (principal, record, PermissionType::Read)).await?;
        let tenant = principal.tenant_id;
        let rows = sqlx::query(select_attachment!(
            "WHERE tenant_id = $1 AND attached_to_record_type = $2 AND attached_to_id = $3 \
             ORDER BY id"
        ))
        .bind(tenant.0)
        .bind(record.record_type)
        .bind(record.id)
        .fetch_all(conn)
        .await?;
        rows.iter().map(|row| attachment_from_row(row, tenant)).collect()
    }
}
