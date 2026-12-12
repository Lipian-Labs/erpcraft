// SPDX-License-Identifier: AGPL-3.0-only
//! The feed's three reads of the audit log. Every write through the API already inserts its
//! audit row in its own transaction; the feed only reads those rows, so it adds no write path.
//!
//! A row is released only when its transaction id is below the current snapshot's `xmin`:
//! every transaction that could still insert a row with a smaller position has then ended. The
//! released rows are read in position order (`txid`, then `id`), so a reader that remembers the
//! last position it read never skips a row that committed late. `xmin` is taken once per
//! statement (the `horizon` CTE), from the snapshot the statement reads with.
//!
//! sqlx here has no `xid8` type: the transaction id crosses as `bigint` through text, which
//! holds every id Postgres hands out (they would pass 2^63 only after billions of years of
//! transactions at a million a second).

use sqlx::postgres::PgPool;

use super::cursor::Position;
use super::row::RawRow;

/// The newest released position, or none while no row is released.
const FRONTIER: &str = "\
    WITH horizon AS MATERIALIZED (SELECT pg_snapshot_xmin(pg_current_snapshot()) AS xmin) \
    SELECT a.txid::text::bigint, a.id \
      FROM audit_log AS a \
     WHERE a.txid < (SELECT xmin FROM horizon) \
     ORDER BY a.txid DESC, a.id DESC \
     LIMIT 1";

/// Released rows after a position, in position order, optionally of one tenant, record type
/// and record.
const RELEASED_AFTER: &str = "\
    WITH horizon AS MATERIALIZED (SELECT pg_snapshot_xmin(pg_current_snapshot()) AS xmin) \
    SELECT a.txid::text::bigint, a.id, a.tenant_id, a.record_type::text, a.record_id, \
           a.operation::text, (extract(epoch FROM a.recorded_at) * 1000000)::bigint, \
           a.changes::text \
      FROM audit_log AS a \
     WHERE a.txid < (SELECT xmin FROM horizon) \
       AND (a.txid, a.id) > ($1::bigint::text::xid8, $2::bigint) \
       AND ($3::bigint IS NULL OR a.tenant_id = $3) \
       AND ($4::text IS NULL OR a.record_type = $4) \
       AND ($5::bigint IS NULL OR a.record_id = $5) \
     ORDER BY a.txid, a.id \
     LIMIT $6";

/// Whether any committed row lies after a position, released or not.
const ANY_AFTER: &str = "\
    SELECT EXISTS (SELECT 1 FROM audit_log \
                    WHERE (txid, id) > ($1::bigint::text::xid8, $2::bigint))";

/// Which released rows to read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slice<'a> {
    /// Only rows after this position.
    pub(crate) after: Position,
    /// Only this tenant's rows, or every tenant's.
    pub(crate) tenant: Option<i64>,
    /// Only rows of this record type.
    pub(crate) record_type: Option<&'a str>,
    /// Only rows of this record.
    pub(crate) record_id: Option<i64>,
    /// At most this many rows.
    pub(crate) limit: u32,
}

impl Slice<'_> {
    /// Every tenant's rows after `after`, at most `limit`.
    pub(crate) fn all(after: Position, limit: u32) -> Self {
        Self { after, tenant: None, record_type: None, record_id: None, limit }
    }
}

/// The newest released position, or [`Position::START`] while no row is released.
///
/// # Errors
/// The database's error.
pub(crate) async fn frontier(pool: &PgPool) -> Result<Position, sqlx::Error> {
    let row: Option<(i64, i64)> = sqlx::query_as(FRONTIER).fetch_optional(pool).await?;
    Ok(row.map_or(Position::START, |(txid, id)| Position { txid, id }))
}

/// The released rows `slice` names, in position order.
///
/// # Errors
/// The database's error.
pub(crate) async fn released(pool: &PgPool, slice: Slice<'_>) -> Result<Vec<RawRow>, sqlx::Error> {
    sqlx::query_as(RELEASED_AFTER)
        .bind(slice.after.txid)
        .bind(slice.after.id)
        .bind(slice.tenant)
        .bind(slice.record_type)
        .bind(slice.record_id)
        .bind(i64::from(slice.limit))
        .fetch_all(pool)
        .await
}

/// Whether a committed row lies after `after`, released or not. After reading every released
/// row, `true` means some row is held back by an older transaction still running.
///
/// # Errors
/// The database's error.
pub(crate) async fn any_after(pool: &PgPool, after: Position) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(ANY_AFTER).bind(after.txid).bind(after.id).fetch_one(pool).await
}
