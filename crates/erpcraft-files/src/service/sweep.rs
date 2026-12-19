// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py,
// frappe/utils/file_manager.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT;
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT (file_manager.py).
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`AttachmentService::sweep`]: removing content no attachment row needs any more.
//!
//! Deleting an attachment, or the record it belongs to, deletes rows only; a statement trigger
//! queues each deleted row's tenant and digest (`attachment_sweep_queue`,
//! `20261215100000_attachments.sql`) with `INSERT ... SELECT ... ON CONFLICT DO NOTHING`. The
//! sweep removes the content of each queued pair if no row of that tenant has that digest any
//! more, as Frappe's `File._delete_file_on_disk` keeps a file while another File row has its
//! hash. Content is never removed inside the transaction that deleted the rows, because that
//! transaction may still roll back.
//!
//! The queue holds every tenant's pairs, and row-level security (#21) shows the application role
//! no tenant's rows unless its transaction set one. So the queue is read through
//! `attachment_sweep_next`, a function of the tables' owner that lists the pairs of every tenant
//! a sweep takes next and refuses inside a transaction that set a tenant; each pair is then swept
//! in a transaction that sets the pair's tenant, which sees that tenant's queue entry and rows, as
//! the steps below need, and nothing of any other tenant's.
//!
//! **The order** (`20270102090000_attachment_sweep_tried_at.sql`): pairs no sweep has tried yet,
//! oldest first, then the least recently tried. Before each pair the sweep records the try
//! (`attachment_sweep_mark_tried`, on the pool with no tenant set, so the try is committed on its
//! own and stamped with the database's clock), so a pair whose removal keeps failing goes behind
//! the others and can't fill every batch: a pair queued after any number of failing ones is
//! reached within (failing pairs ahead of it / the batch size) + 1 passes. A pair another
//! transaction holds (another sweep has taken it) is not waited for: it counts as busy and is left
//! to that sweep. A pair gone since the queue was read counts as nothing, as before. What a stop
//! leaves at each point:
//!
//! - before the try is recorded: nothing changed; the pair keeps its place;
//! - after it, before the pair's transaction commits (a crash, a failed removal, a busy pair):
//!   the pair stays queued, marked as tried, so it comes back after the pairs never tried and
//!   those tried less recently; its transaction's work is rolled back as below;
//! - after the commit: the pair has left the queue, as before.
//!
//! An older sweep that records no try reads through the same function, so it takes the same
//! order; the pairs only it fails keep no try and the old order among themselves.
//!
//! Each pair is then swept in a transaction of its own at `READ COMMITTED` (set first, then the
//! pair's tenant), in this order:
//!
//! 1. **The content's advisory lock**, the one an upload of the same content takes, tried
//!    without waiting: an upload in progress leaves the pair queued (`busy`), so no upload can
//!    slip in between the check and the removal.
//! 2. **The queue entry is deleted first.** A delete of a row with this digest that runs from
//!    now on queues the pair again: its trigger's `ON CONFLICT DO NOTHING` meets the entry this
//!    transaction is deleting, waits for this transaction to end (an insert that conflicts with
//!    a row an open transaction deletes waits for it), and once this one commits finds no
//!    conflict and inserts a fresh entry for the next sweep. If this transaction rolls back, the
//!    entry is back and the trigger's insert does nothing.
//! 3. **Then the rows are counted**, in a statement of its own, so with a snapshot taken after
//!    the entry's delete: a delete that committed before it is seen (no row: the content goes).
//!    A row with this digest that another transaction has deleted but not committed is still
//!    seen; its trigger may have run before step 2 and done nothing (the entry was there then),
//!    so if this sweep cleared the entry and kept the content, the content would be orphaned for
//!    good once that delete commits. So such a row makes the pair `busy`: the transaction rolls
//!    back and the entry stays for the next sweep. Which rows are being deleted is read from
//!    the row's `xmax` (the deleting transaction's id; 0 when none) and that transaction's
//!    status (`pg_xact_status`): in progress, or committed since the snapshot, counts as being
//!    deleted; aborted counts as a row that stays. Nothing else locks or updates attachment rows
//!    (the application may not update them, and no foreign key points at them), so a non-zero
//!    `xmax` is always a delete.
//! 4. **No row left: the content is removed from the store, then the transaction commits.** If
//!    the removal fails, the transaction rolls back and the entry stays. If the process stops
//!    after the removal but before the commit, the next sweep removes nothing again, which is
//!    harmless (a removal of missing content succeeds).
//!
//! The content's lock lives only as long as the transaction, so nothing may end the transaction
//! while the store is removing the content: the transaction is exempt from
//! `idle_in_transaction_session_timeout` (`SET LOCAL ... = 0`), and erpcraft-server never drops a
//! sweep part way (it runs sweeps on tasks of their own and waits for them at shutdown). What is
//! left is a process killed outright while a removal request is in flight (see the README).
//!
//! A failure on one pair does not stop the sweep: it is counted, the first one is kept for the
//! caller to log, and the sweep goes on to the next pair. The sweep asks its stop predicate
//! before each pair, never inside one, so a pair whose removal has begun is finished.

use erpcraft_auth::{TenantId, set_tenant};
use sqlx::postgres::PgPool;

use crate::digest::{ContentKey, Sha256Digest};
use crate::error::FileError;
use crate::service::AttachmentService;
use crate::service::row::try_lock_content;
use crate::store::ContentStore;

/// What one sweep did. A removal that failed is not an error of the sweep: it is counted in
/// `failed`, with the first one's cause, and its content stays queued, so a caller must look.
#[derive(Debug, Default)]
#[must_use = "a sweep reports failed removals here, not as an error"]
pub struct SweepReport {
    /// Contents removed from the store: no row of their tenant had their digest.
    pub removed: u64,
    /// Contents kept, because a row of their tenant still had their digest.
    pub kept: u64,
    /// Contents left queued: an upload of the same content held their lock, a row with their
    /// digest was being deleted by a transaction not yet ended, or another sweep held their
    /// queue entry.
    pub busy: u64,
    /// Contents left queued because sweeping them failed (the store or the database).
    pub failed: u64,
    /// The first failure, for the caller to log; the others are only counted.
    pub first_error: Option<FileError>,
    /// `true` if the stop predicate ended the sweep before every queued content it read.
    pub stopped: bool,
}

impl SweepReport {
    /// Counts one content's outcome.
    fn count(&mut self, outcome: Result<Swept, FileError>) {
        let counter = match outcome {
            Ok(Swept::Removed) => &mut self.removed,
            Ok(Swept::Kept) => &mut self.kept,
            Ok(Swept::Busy) => &mut self.busy,
            Ok(Swept::Gone) => return,
            Err(error) => {
                self.first_error.get_or_insert(error);
                &mut self.failed
            }
        };
        *counter = counter.saturating_add(1);
    }
}

/// What happened to one queued content.
enum Swept {
    Removed,
    Kept,
    Busy,
    /// Another sweep took the entry after this one read the queue.
    Gone,
}

/// Rows of `$1`'s with digest `$2`, as staying (no delete, or an aborted one) and going (a
/// delete in progress, or committed after this statement's snapshot). `xmax` is a 32-bit
/// transaction id; `pg_xact_status` takes a 64-bit one, so the epoch is taken from the
/// snapshot's horizon (the next id to be handed out): an `xmax` below the horizon's low 32 bits
/// is of the horizon's epoch. One at or above them is either newer than the snapshot or more than
/// 2^32 transactions old (long since frozen away by vacuum); it counts as going, which only
/// leaves the pair queued for the next sweep.
const COUNT_ROWS: &str = "\
    WITH horizon AS ( \
        SELECT pg_snapshot_xmax(pg_current_snapshot())::text::bigint AS next \
    ), deleters AS ( \
        SELECT a.xmax::text::bigint AS xid FROM attachment AS a \
         WHERE a.tenant_id = $1 AND a.sha256 = $2 \
    ), statuses AS ( \
        SELECT CASE \
                 WHEN d.xid = 0 THEN 'none' \
                 WHEN d.xid >= (h.next & 4294967295) THEN 'in progress' \
                 ELSE pg_xact_status((((h.next >> 32) << 32) + d.xid)::text::xid8) \
               END AS status \
          FROM deleters AS d CROSS JOIN horizon AS h \
    ) \
    SELECT count(*) FILTER (WHERE status IS NULL OR status IN ('none', 'aborted')), \
           count(*) FILTER (WHERE status IN ('in progress', 'committed')) \
      FROM statuses";

/// Records, by the database's clock, that a sweep begins on one queued pair of any tenant; on the
/// pool, with no tenant set, as the function requires. Answers [`TRIED`], [`BUSY`] or [`GONE`].
const MARK_TRIED: &str = "SELECT attachment_sweep_mark_tried($1::bigint, $2::text)";

/// [`MARK_TRIED`]'s answer: the try is recorded; sweep the pair.
const TRIED: &str = "tried";

/// [`MARK_TRIED`]'s answer: another transaction holds the pair's queue entry (another sweep).
const BUSY: &str = "busy";

/// [`MARK_TRIED`]'s answer: the pair has left the queue since it was read.
const GONE: &str = "gone";

impl<S: ContentStore> AttachmentService<S> {
    /// Sweeps up to `limit` queued contents, never tried first, then the least recently tried
    /// (see the module documentation), to the end. Call it after a transaction that deleted
    /// attachments or records commits, and from a periodic job.
    ///
    /// # Errors
    /// [`FileError::Database`] only if the queue can't be read; a failure on one content (its
    /// digest malformed, the store or the database) is counted in the report (`failed`,
    /// `first_error`) and the sweep goes on.
    pub async fn sweep(&self, pool: &PgPool, limit: i64) -> Result<SweepReport, FileError> {
        self.sweep_until(pool, limit, &|| false).await
    }

    /// As [`AttachmentService::sweep`], asking `stop` before each content and ending when it
    /// says so (`stopped` in the report). A content whose sweep has begun is finished first.
    ///
    /// # Errors
    /// As [`AttachmentService::sweep`].
    pub async fn sweep_until(
        &self,
        pool: &PgPool,
        limit: i64,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<SweepReport, FileError> {
        // Never tried first, then the least recently tried, every tenant's; on the pool, with no
        // tenant set, as the function requires.
        let queued: Vec<(i64, String)> =
            sqlx::query_as("SELECT tenant_id, sha256 FROM attachment_sweep_next($1::bigint)")
                .bind(limit)
                .fetch_all(pool)
                .await?;
        let mut report = SweepReport::default();
        for (tenant, digest) in queued {
            if stop() {
                report.stopped = true;
                break;
            }
            let outcome = match Sha256Digest::parse(&digest) {
                Ok(digest) => self.try_one(pool, &ContentKey::new(TenantId(tenant), digest)).await,
                Err(_) => Err(FileError::MalformedRow("queued digest is not a SHA-256 digest")),
            };
            report.count(outcome);
        }
        Ok(report)
    }

    /// Records the try on one queued content, committed on its own, then sweeps it, unless
    /// another sweep holds its entry (busy) or it has gone. The try stays recorded whatever the
    /// sweep then does, so a content whose removal keeps failing goes behind the others.
    async fn try_one(&self, pool: &PgPool, key: &ContentKey) -> Result<Swept, FileError> {
        let marked: String = sqlx::query_scalar(MARK_TRIED)
            .bind(key.tenant.0)
            .bind(key.digest.as_str())
            .fetch_one(pool)
            .await?;
        match marked.as_str() {
            TRIED => self.sweep_one(pool, key).await,
            BUSY => Ok(Swept::Busy),
            GONE => Ok(Swept::Gone),
            _ => Err(FileError::MalformedRow("the sweep's try was answered with an unknown state")),
        }
    }

    /// Sweeps one queued content in a transaction of its own, in the order the module
    /// documentation gives. Every way out but the commit rolls the transaction back (an error
    /// drops it, which rolls it back), so the entry stays queued.
    async fn sweep_one(&self, pool: &PgPool, key: &ContentKey) -> Result<Swept, FileError> {
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").execute(&mut *tx).await?;
        // After the isolation level, which must come first: the queue entry and the rows counted
        // are this tenant's, and row-level security shows no others.
        set_tenant(&mut tx, key.tenant).await?;
        // The transaction sits idle while the store removes the content, and the content's lock
        // lives only as long as the transaction. A pool that ends sessions idle in a transaction
        // (`idle_in_transaction_session_timeout`, set by erpcraft-server's pool) would end it
        // during a slow removal, release the lock while the removal still runs, and let an
        // upload of the same content find it, skip storing it, commit, and lose it. So this
        // transaction, and only this one, is exempt; it still ends when the sweep does.
        sqlx::query("SET LOCAL idle_in_transaction_session_timeout = 0").execute(&mut *tx).await?;
        if !try_lock_content(&mut tx, key).await? {
            tx.rollback().await?;
            return Ok(Swept::Busy);
        }
        let taken =
            sqlx::query("DELETE FROM attachment_sweep_queue WHERE tenant_id = $1 AND sha256 = $2")
                .bind(key.tenant.0)
                .bind(key.digest.as_str())
                .execute(&mut *tx)
                .await?;
        if taken.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(Swept::Gone);
        }
        let (staying, going): (i64, i64) = sqlx::query_as(COUNT_ROWS)
            .bind(key.tenant.0)
            .bind(key.digest.as_str())
            .fetch_one(&mut *tx)
            .await?;
        if going > 0 {
            // Puts the entry back: the delete in progress may have found it and queued nothing.
            tx.rollback().await?;
            return Ok(Swept::Busy);
        }
        if staying == 0 {
            self.store.delete(key).await?;
        }
        tx.commit().await?;
        Ok(if staying == 0 { Swept::Removed } else { Swept::Kept })
    }
}
