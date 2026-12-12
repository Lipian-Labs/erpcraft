// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py,
// frappe/utils/file_manager.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT;
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT (file_manager.py).
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`AttachmentService::delete`]: deleting an attachment row.
//!
//! Deleting an attachment, or the record it belongs to, deletes rows only; the database queues
//! each deleted row's tenant and digest (`attachment_sweep_queue`), and the sweep (`sweep.rs`)
//! later removes the content no row of the tenant has any more, as Frappe's
//! `File._delete_file_on_disk` keeps a file while another File row has its hash. Content is never
//! removed inside the transaction that deleted the rows, because that transaction may still roll
//! back.

use erpcraft_auth::Principal;
use erpcraft_meta::PermissionType;
use sqlx::PgConnection;

use crate::error::FileError;
use crate::service::row::load_attachment;
use crate::service::{Attachment, AttachmentService, authorize_on_record};
use crate::store::ContentStore;

impl<S: ContentStore> AttachmentService<S> {
    /// Deletes the attachment `id` of the principal's tenant, on the caller's connection or
    /// transaction. Its content goes at the next [`AttachmentService::sweep`] after the commit,
    /// if no other row of the tenant has it.
    ///
    /// # Errors
    /// [`FileError::NotFound`] if the tenant has no such attachment, [`FileError::Refused`] if the
    /// user may not write its record, or [`FileError::Database`].
    pub async fn delete(
        &self,
        conn: &mut PgConnection,
        (principal, id): (Principal, i64),
    ) -> Result<Attachment, FileError> {
        let attachment = load_attachment(conn, (principal.tenant_id, id)).await?;
        let operation = (principal, attachment.record(), PermissionType::Write);
        authorize_on_record(conn, &self.schema, operation).await?;
        sqlx::query("DELETE FROM attachment WHERE tenant_id = $1 AND id = $2")
            .bind(principal.tenant_id.0)
            .bind(id)
            .execute(conn)
            .await?;
        Ok(attachment)
    }
}
