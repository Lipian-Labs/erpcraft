// SPDX-License-Identifier: AGPL-3.0-only
//! The SQL the service shares: reading attachment rows, and the lock that keeps an upload and
//! the sweep of the same content apart.
//!
//! Every query names the tenant and binds every value; the SQL itself is fixed text. Behind the
//! `WHERE tenant_id`, row-level security (#21) shows the caller's transaction only the rows of the
//! tenant it set.

use erpcraft_auth::TenantId;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::digest::{ContentKey, Sha256Digest};
use crate::error::FileError;
use crate::service::Attachment;

/// The first key of the advisory locks on contents ("KFIL"), so they cannot meet another use of
/// advisory locks; the second key is `hashtext` of the content's storage path. Two contents whose
/// hashes collide only wait for each other.
const CONTENT_LOCK_SPACE: i32 = 0x4B46_494C;

/// Waits for, then holds until the transaction ends, the lock on one tenant's content.
const LOCK_CONTENT: &str = "SELECT pg_advisory_xact_lock($1, hashtext($2))";

/// Takes the lock on one tenant's content if it is free, holding it until the transaction ends.
const TRY_LOCK_CONTENT: &str = "SELECT pg_try_advisory_xact_lock($1, hashtext($2))";

/// `SELECT` of every column an [`Attachment`] needs, followed by the rest of the query.
macro_rules! select_attachment {
    ($rest:literal) => {
        concat!(
            "SELECT id, name, attached_to_record_type, attached_to_id, file_name, file_size, \
             content_type, sha256, is_private FROM attachment ",
            $rest
        )
    };
}
pub(crate) use select_attachment;

/// Holds the lock on `key`'s content until the transaction on `conn` ends, waiting for it if the
/// sweep has it. Outside a transaction it would end at once, so only the upload, which holds a
/// transaction, calls it.
pub(crate) async fn lock_content(
    conn: &mut PgConnection,
    key: &ContentKey,
) -> Result<(), FileError> {
    sqlx::query(LOCK_CONTENT).bind(CONTENT_LOCK_SPACE).bind(key.path()).execute(conn).await?;
    Ok(())
}

/// Takes the lock on `key`'s content until the transaction on `conn` ends, if nobody holds it.
pub(crate) async fn try_lock_content(
    conn: &mut PgConnection,
    key: &ContentKey,
) -> Result<bool, FileError> {
    let locked: bool = sqlx::query_scalar(TRY_LOCK_CONTENT)
        .bind(CONTENT_LOCK_SPACE)
        .bind(key.path())
        .fetch_one(conn)
        .await?;
    Ok(locked)
}

/// The attachment `id` of `tenant`, or [`FileError::NotFound`].
pub(crate) async fn load_attachment(
    conn: &mut PgConnection,
    (tenant, id): (TenantId, i64),
) -> Result<Attachment, FileError> {
    let row = sqlx::query(select_attachment!("WHERE tenant_id = $1 AND id = $2"))
        .bind(tenant.0)
        .bind(id)
        .fetch_optional(conn)
        .await?;
    match row {
        Some(row) => attachment_from_row(&row, tenant),
        None => Err(FileError::NotFound),
    }
}

/// An [`Attachment`] from a row selected by [`select_attachment`].
pub(crate) fn attachment_from_row(row: &PgRow, tenant: TenantId) -> Result<Attachment, FileError> {
    let size: i64 = row.try_get("file_size")?;
    let digest: String = row.try_get("sha256")?;
    Ok(Attachment {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        tenant,
        record_type: row.try_get("attached_to_record_type")?,
        record_id: row.try_get("attached_to_id")?,
        file_name: row.try_get("file_name")?,
        size: u64::try_from(size).map_err(|_| FileError::MalformedRow("negative file size"))?,
        content_type: row.try_get("content_type")?,
        digest: Sha256Digest::parse(&digest)
            .map_err(|_| FileError::MalformedRow("not a SHA-256 digest"))?,
        is_private: row.try_get("is_private")?,
    })
}
