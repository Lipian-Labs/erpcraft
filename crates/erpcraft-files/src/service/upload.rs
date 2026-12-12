// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py,
// frappe/utils/file_manager.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT;
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT (file_manager.py).
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`AttachmentService::upload`]: check, authorize, lock, write the row, store the content.
//!
//! The order is what makes a crash harmless. The checks and the permission run first, so a
//! refused upload stores nothing and writes nothing. Then, on the caller's transaction: the lock
//! on the content (the sweep takes the same one before it removes content, so it cannot remove
//! what this upload is about to rely on), the row, and last the content, unless the tenant has
//! it already (Frappe's `save_file` reuses a file with the same hash the same way). The row is
//! only seen once the caller commits, after the content is stored. A crash (or a rollback)
//! after the content is stored leaves at worst content no row names: it takes space but nobody
//! can reach it, and a later upload of the same content reuses it. It never leaves a row without
//! content. Such content is not queued for the sweep (the queue row would roll back with the
//! rest); finding it needs a listing of the store, which is left for later.
//!
//! The content is stored while the caller's transaction sits idle, so a pool that ends sessions
//! idle in a transaction (`idle_in_transaction_session_timeout`) can end it during a slow
//! `put`. Unlike the sweep (which exempts its transaction, `sweep.rs`), the upload keeps the
//! time-out: a session ended there only fails the upload, its row rolls back, and the content
//! the `put` still writes is content no row names, the harmless case above. An upload of the
//! same content that takes the lock meanwhile stores it itself if it is not there yet.

use erpcraft_meta::PermissionType;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::checks::{CheckError, CheckedFile, check_upload};
use crate::digest::ContentKey;
use crate::error::FileError;
use crate::service::row::{attachment_from_row, lock_content};
use crate::service::{Attachment, AttachmentService, Upload, authorize_on_record, run_blocking};
use crate::store::ContentStore;

/// Postgres's SQLSTATE for a foreign key refusing a row; the attachment trigger raises it when
/// the record is gone.
const FOREIGN_KEY_VIOLATION: &str = "23503";

/// Inserts an attachment row, named by a random UUID, and returns it.
const INSERT_ATTACHMENT: &str = "INSERT INTO attachment \
     (tenant_id, name, attached_to_record_type, attached_to_id, file_name, file_size, \
      content_type, sha256, storage_key, is_private) \
     VALUES ($1, gen_random_uuid()::text, $2, $3, $4, $5, $6, $7, $8, $9) \
     RETURNING id, name, attached_to_record_type, attached_to_id, file_name, file_size, \
               content_type, sha256, is_private";

impl<S: ContentStore> AttachmentService<S> {
    /// Attaches a file to a record, on the caller's transaction `tx`. The caller commits; if this
    /// returns an error, the caller must roll back.
    ///
    /// # Errors
    /// [`FileError::Rejected`] for a file that fails a check, [`FileError::Refused`] if the user
    /// may not write the record, [`FileError::NotFound`] if the tenant has no such record,
    /// [`FileError::Storage`] or [`FileError::Database`] if either fails.
    pub async fn upload(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        upload: Upload<'_>,
    ) -> Result<Attachment, FileError> {
        let checked = self.check(&upload).await?;
        let operation = (upload.principal, upload.record, PermissionType::Write);
        authorize_on_record(tx, &self.schema, operation).await?;
        let key = ContentKey::new(upload.principal.tenant_id, checked.digest.clone());
        lock_content(tx, &key).await?;
        let attachment = insert_row(tx, (&upload, &checked, &key)).await?;
        if !self.store.exists(&key).await? {
            self.store.put(&key, upload.content.clone()).await?;
        }
        Ok(attachment)
    }

    /// The checks of [`check_upload`], on a blocking thread.
    async fn check(&self, upload: &Upload<'_>) -> Result<CheckedFile, FileError> {
        let file_name = upload.file_name.to_owned();
        let content = upload.content.clone();
        let limits = self.limits.clone();
        let checked = run_blocking(move || check_upload(&file_name, &content, &limits)).await??;
        Ok(checked)
    }
}

/// Writes the attachment row for `upload`.
async fn insert_row(
    conn: &mut PgConnection,
    (upload, checked, key): (&Upload<'_>, &CheckedFile, &ContentKey),
) -> Result<Attachment, FileError> {
    let size = i64::try_from(checked.size)
        .map_err(|_| CheckError::TooLarge { max: i64::MAX.unsigned_abs() })?;
    let row = sqlx::query(INSERT_ATTACHMENT)
        .bind(key.tenant.0)
        .bind(upload.record.record_type)
        .bind(upload.record.id)
        .bind(checked.file_name.as_str())
        .bind(size)
        .bind(checked.kind.content_type())
        .bind(checked.digest.as_str())
        .bind(key.path())
        .bind(upload.is_private)
        .fetch_one(conn)
        .await
        .map_err(record_gone)?;
    attachment_from_row(&row, key.tenant)
}

/// [`FileError::NotFound`] if the trigger found no record (it went since the permission check),
/// [`FileError::Database`] otherwise.
fn record_gone(error: sqlx::Error) -> FileError {
    let record_missing = error
        .as_database_error()
        .and_then(|db| db.code())
        .is_some_and(|code| code.as_ref() == FOREIGN_KEY_VIOLATION);
    if record_missing { FileError::NotFound } else { FileError::Database(error) }
}
