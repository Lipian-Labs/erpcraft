// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py,
// frappe/utils/file_manager.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT;
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT (file_manager.py).
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`AttachmentService::delete`] and [`AttachmentService::sweep`].
//!
//! Deleting an attachment, or the record it belongs to, deletes rows only; the database queues
//! each deleted row's tenant and digest (`attachment_sweep_queue`). The sweep then removes the
//! content of each queued pair from the store if no row of that tenant has that digest any
//! more, as Frappe's `File._delete_file_on_disk` keeps a file while another File row has its
//! hash. Content is never removed inside the transaction that deleted the rows, because that
//! transaction may still roll back.
//!
//! Each pair is swept in a transaction of its own, at `READ COMMITTED`, holding the advisory lock
//! an upload of the same content takes, so the check sees every committed row and no upload can
//! slip in between the check and the removal. A pair whose lock is busy is left for the next
//! sweep. If removing the content fails, the transaction rolls back and the pair stays queued; if
//! the process stops after the removal but before the commit, the next sweep removes nothing
//! again, which is harmless.

use erpcraft_auth::{Principal, TenantId};
use erpcraft_meta::PermissionType;
use sqlx::PgConnection;
use sqlx::postgres::PgPool;

use crate::digest::{ContentKey, Sha256Digest};
use crate::error::FileError;
use crate::service::row::{load_attachment, try_lock_content};
use crate::service::{Attachment, AttachmentService, authorize_on_record};
use crate::store::ContentStore;

/// What one sweep did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Contents removed from the store: no row of their tenant had their digest.
    pub removed: u64,
    /// Contents kept, because a row of their tenant still had their digest.
    pub kept: u64,
    /// Contents left queued, because an upload of the same content held their lock.
    pub busy: u64,
}

/// What happened to one queued content.
enum Swept {
    Removed,
    Kept,
    Busy,
}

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

    /// Sweeps up to `limit` queued contents, oldest first. Call it after a transaction that
    /// deleted attachments or records commits, and from a periodic job.
    ///
    /// # Errors
    /// [`FileError::Storage`] or [`FileError::Database`]; the contents swept before the failure
    /// stay swept, the rest stay queued.
    pub async fn sweep(&self, pool: &PgPool, limit: i64) -> Result<SweepReport, FileError> {
        let queued: Vec<(i64, String)> = sqlx::query_as(
            "SELECT tenant_id, sha256 FROM attachment_sweep_queue ORDER BY queued_at LIMIT $1",
        )
        .bind(limit)
        .fetch_all(pool)
        .await?;
        let mut report = SweepReport::default();
        for (tenant, digest) in queued {
            let digest = Sha256Digest::parse(&digest)
                .map_err(|_| FileError::MalformedRow("queued digest is not a SHA-256 digest"))?;
            let key = ContentKey::new(TenantId(tenant), digest);
            match self.sweep_one(pool, &key).await? {
                Swept::Removed => report.removed = report.removed.saturating_add(1),
                Swept::Kept => report.kept = report.kept.saturating_add(1),
                Swept::Busy => report.busy = report.busy.saturating_add(1),
            }
        }
        Ok(report)
    }

    /// Sweeps one queued content in a transaction of its own.
    async fn sweep_one(&self, pool: &PgPool, key: &ContentKey) -> Result<Swept, FileError> {
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").execute(&mut *tx).await?;
        if !try_lock_content(&mut tx, key).await? {
            tx.rollback().await?;
            return Ok(Swept::Busy);
        }
        let referenced: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM attachment WHERE tenant_id = $1 AND sha256 = $2)",
        )
        .bind(key.tenant.0)
        .bind(key.digest.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if !referenced {
            self.store.delete(key).await?;
        }
        sqlx::query("DELETE FROM attachment_sweep_queue WHERE tenant_id = $1 AND sha256 = $2")
            .bind(key.tenant.0)
            .bind(key.digest.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(if referenced { Swept::Kept } else { Swept::Removed })
    }
}
