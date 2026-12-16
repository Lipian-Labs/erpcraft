// SPDX-License-Identifier: AGPL-3.0-only
//! The feed's reads of the audit log. Every write through the API already inserts its audit row
//! in its own transaction; the feed only reads those rows, so it adds no write path.
//!
//! A row is released only when its transaction id is below the current snapshot's `xmin`:
//! every transaction that could still insert a row with a smaller position has then ended. The
//! released rows are read in position order (`txid`, then `id`), so a reader that remembers the
//! last position it read never skips a row that committed late. `xmin` is taken once per
//! statement (the `horizon` CTE), from the snapshot the statement reads with, so the horizon and
//! the rows are always read with one snapshot.
//!
//! Row-level security (#21) shows a transaction only the audit rows of the tenant it set, so the
//! reads come in two kinds, kept apart by their types:
//!
//! - **Every tenant** ([`AllTenants`]): the reader's rounds, the frontier and whether any row lies
//!   after a position. These go through functions of the tables' owner
//!   (`change_feed_released`, `change_feed_frontier`, `change_feed_any_after`, in `erpcraft-db`'s
//!   `migrations/20261227090000_tenant_isolation.sql`), on the pool with no tenant set, as they
//!   require; each is one statement that takes the horizon and reads the rows together.
//! - **One tenant** ([`OneTenant`]): a subscription's catch-up, which reads `audit_log` itself in
//!   a transaction that set that tenant, so another tenant's row could not be read even if the
//!   query forgot its `tenant_id`.
//!
//! sqlx here has no `xid8` type: the transaction id crosses as `bigint` through text, which
//! holds every id Postgres hands out (they would pass 2^63 only after billions of years of
//! transactions at a million a second).

use erpcraft_auth::{TenantId, begin_for_tenant};
use sqlx::postgres::PgPool;

use super::cursor::Position;
use super::row::RawRow;

/// The newest released position of any tenant, or no row while none is released.
const FRONTIER: &str = "SELECT txid, id FROM change_feed_frontier()";

/// Every tenant's released rows after a position, in position order, at most `$3`.
const RELEASED_ALL: &str = "\
    SELECT txid, id, tenant_id, record_type, record_id, operation, recorded_at_micros, changes \
      FROM change_feed_released($1::bigint, $2::bigint, $3::bigint)";

/// One tenant's released rows of one record type after a position, optionally of one record,
/// in position order. Run in a transaction that set the tenant `$3`.
const RELEASED_FOR_TENANT: &str = "\
    WITH horizon AS MATERIALIZED (SELECT pg_snapshot_xmin(pg_current_snapshot()) AS xmin) \
    SELECT a.txid::text::bigint, a.id, a.tenant_id, a.record_type::text, a.record_id, \
           a.operation::text, (extract(epoch FROM a.recorded_at) * 1000000)::bigint, \
           a.changes::text \
      FROM audit_log AS a \
     WHERE a.txid < (SELECT xmin FROM horizon) \
       AND (a.txid, a.id) > ($1::bigint::text::xid8, $2::bigint) \
       AND a.tenant_id = $3 \
       AND a.record_type = $4 \
       AND ($5::bigint IS NULL OR a.record_id = $5) \
     ORDER BY a.txid, a.id \
     LIMIT $6";

/// Whether any committed row of any tenant lies after a position, released or not.
const ANY_AFTER: &str = "SELECT change_feed_any_after($1::bigint, $2::bigint)";

/// Every tenant's released rows after a position: what the reader reads each round.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AllTenants {
    /// Only rows after this position.
    pub(crate) after: Position,
    /// At most this many rows.
    pub(crate) limit: u32,
}

/// One tenant's released rows: what a subscription's catch-up reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OneTenant<'a> {
    /// The tenant, set on the transaction that reads.
    pub(crate) tenant: TenantId,
    /// Only rows after this position.
    pub(crate) after: Position,
    /// Only rows of this record type.
    pub(crate) record_type: &'a str,
    /// Only rows of this record.
    pub(crate) record_id: Option<i64>,
    /// At most this many rows.
    pub(crate) limit: u32,
}

/// The newest released position of any tenant, or [`Position::START`] while no row is
/// released.
///
/// # Errors
/// The database's error.
pub(crate) async fn frontier(pool: &PgPool) -> Result<Position, sqlx::Error> {
    let row: Option<(i64, i64)> = sqlx::query_as(FRONTIER).fetch_optional(pool).await?;
    Ok(row.map_or(Position::START, |(txid, id)| Position { txid, id }))
}

/// Every tenant's released rows `slice` names, in position order.
///
/// # Errors
/// The database's error.
pub(crate) async fn released_all(
    pool: &PgPool,
    slice: AllTenants,
) -> Result<Vec<RawRow>, sqlx::Error> {
    sqlx::query_as(RELEASED_ALL)
        .bind(slice.after.txid)
        .bind(slice.after.id)
        .bind(i64::from(slice.limit))
        .fetch_all(pool)
        .await
}

/// One tenant's released rows `slice` names, in position order, read in a transaction that set
/// that tenant.
///
/// # Errors
/// The database's error.
pub(crate) async fn released_for_tenant(
    pool: &PgPool,
    slice: OneTenant<'_>,
) -> Result<Vec<RawRow>, sqlx::Error> {
    let mut tx = begin_for_tenant(pool, slice.tenant).await?;
    let rows: Vec<RawRow> = sqlx::query_as(RELEASED_FOR_TENANT)
        .bind(slice.after.txid)
        .bind(slice.after.id)
        .bind(slice.tenant.0)
        .bind(slice.record_type)
        .bind(slice.record_id)
        .bind(i64::from(slice.limit))
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(rows)
}

/// Whether a committed row of any tenant lies after `after`, released or not. After reading
/// every released row, `true` means some row is held back by an older transaction still running.
///
/// # Errors
/// The database's error.
pub(crate) async fn any_after(pool: &PgPool, after: Position) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(ANY_AFTER).bind(after.txid).bind(after.id).fetch_one(pool).await
}
