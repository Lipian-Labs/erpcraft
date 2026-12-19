// SPDX-License-Identifier: AGPL-3.0-only
//! Listing a tenant's numbering series counters and setting one forward, acting as
//! `erpcraft_owner`, the only role that may write a counter other than through
//! `numbering_series_next` (erpcraft-db's `migrations/20261213090000_numbering_series.sql`).
//!
//! Setting one is one transaction: the tenant is found and set on the transaction, the counter
//! row is locked `FOR UPDATE` (which waits for any create that has taken a number from it and not
//! ended yet, and keeps every later one waiting until the commit, since `numbering_series_next`
//! updates that row), the rule of [`super::rule`] decides on the value it holds then, the row is
//! updated with the rule written into the statement as well (`current < $4`), and erpcraft-audit
//! writes the audit row. A counter that gives that number next already is left alone, and no row
//! is written, so the command can run twice. Only a counter that exists is set: one is made when
//! the first record is named from its pattern and prefix, and a pattern and prefix typed here
//! that no record has been named from could not be checked against the record types.

use erpcraft_audit::{SeriesCounterSet, record_series_counter_set_by_operator};
use erpcraft_auth::TenantId;
use sqlx::{FromRow, PgConnection};

use super::rule::{BelowUsed, CounterMove, plan_move};
use crate::cli::SeriesSetRequest;
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::{begin_as_owner, check_set_up};
use crate::tenant::find_tenant;

/// Tenant `$1`'s counters, by pattern and prefix.
const LIST: &str = "SELECT series, prefix, current FROM numbering_series \
     WHERE tenant_id = $1 ORDER BY series, prefix";

/// Tenant `$1`'s counters for prefix `$2`, of pattern `$3` when it is not null, locked
/// `FOR UPDATE`: the lock `numbering_series_next`'s update waits for, and waits on.
const LOCK: &str = "SELECT series, prefix, current FROM numbering_series \
     WHERE tenant_id = $1 AND prefix = $2 AND ($3::text IS NULL OR series = $3) \
     ORDER BY series FOR UPDATE";

/// Moves the counter forward to `$4`, never back: no row when it is at `$4` or past it.
const MOVE_FORWARD: &str = "UPDATE numbering_series SET current = $4 \
     WHERE tenant_id = $1 AND series = $2 AND prefix = $3 AND current < $4 RETURNING current";

/// One counter of a tenant's numbering series.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct SeriesCounter {
    /// The series pattern, as the record type gives it (`SINV-.YYYY.-.#####`).
    pub series: String,
    /// The prefix the counter is kept by (`SINV-2026-`).
    pub prefix: String,
    /// The last number given out.
    pub current: i64,
}

impl SeriesCounter {
    /// The number the next record named from it gets; none when the counter is at its largest.
    #[must_use]
    pub fn next(&self) -> Option<i64> {
        self.current.checked_add(1)
    }
}

/// What `series set` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetCounter {
    /// The counter, as it is now.
    pub counter: SeriesCounter,
    /// The last number it had given out before.
    pub from: i64,
    /// `false` when it gave that number next already, and nothing was written.
    pub changed: bool,
}

/// Every numbering series counter of the tenant named `tenant`, by pattern and prefix.
///
/// # Errors
/// [`AdminError::UnknownTenant`], what the set-up check refuses, or [`AdminError::Database`].
pub async fn list_series(admin: &Admin, tenant: &str) -> Result<Vec<SeriesCounter>, AdminError> {
    check_set_up(&admin.pool).await?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let tenant = find_tenant(&mut tx, tenant).await?;
    let counters = sqlx::query_as(LIST)
        .bind(tenant)
        .fetch_all(&mut *tx)
        .await
        .map_err(AdminError::database("listing the numbering series"))?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    Ok(counters)
}

/// Sets the counter `request` names to give `request.next` next.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::UnknownSeries`], [`AdminError::AmbiguousSeries`],
/// [`AdminError::SeriesBelowUsed`], [`AdminError::Audit`], what the set-up check refuses, or
/// [`AdminError::Database`]. Nothing is changed by any of them.
pub async fn set_series_next(
    admin: &Admin,
    request: &SeriesSetRequest,
) -> Result<SetCounter, AdminError> {
    check_set_up(&admin.pool).await?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let tenant = TenantId(find_tenant(&mut tx, &request.tenant).await?);
    let counter = lock_counter(&mut tx, tenant, request).await?;
    let below = |refused: BelowUsed| AdminError::SeriesBelowUsed {
        prefix: request.prefix.clone(),
        last_given: refused.last_given,
        asked: request.next.get(),
    };
    let (from, to) = match plan_move(counter.current, request.next).map_err(below)? {
        CounterMove::Unchanged => {
            tx.rollback().await.map_err(AdminError::database("rolling back"))?;
            let from = counter.current;
            return Ok(SetCounter { counter, from, changed: false });
        }
        CounterMove::Forward { from, to } => (from, to),
    };
    if !move_forward(&mut tx, (tenant, &counter, to)).await? {
        return Err(below(BelowUsed { last_given: counter.current }));
    }
    let set = SeriesCounterSet {
        tenant,
        series: &counter.series,
        prefix: &counter.prefix,
        from,
        to,
    };
    record_series_counter_set_by_operator(&mut tx, &set, &admin.operator)
        .await
        .map_err(AdminError::Audit)?;
    tx.commit().await.map_err(AdminError::database("committing the counter"))?;
    Ok(SetCounter { counter: SeriesCounter { current: to, ..counter }, from, changed: true })
}

/// The one counter `request` names in `tenant`, its row locked until the transaction ends.
///
/// # Errors
/// [`AdminError::UnknownSeries`] for none, [`AdminError::AmbiguousSeries`] for more than one, or
/// [`AdminError::Database`].
async fn lock_counter(
    conn: &mut PgConnection,
    tenant: TenantId,
    request: &SeriesSetRequest,
) -> Result<SeriesCounter, AdminError> {
    let mut found: Vec<SeriesCounter> = sqlx::query_as(LOCK)
        .bind(tenant.0)
        .bind(&request.prefix)
        .bind(request.series.as_deref())
        .fetch_all(&mut *conn)
        .await
        .map_err(AdminError::database("locking the numbering series counter"))?;
    if found.len() > 1 {
        let (prefix, count) = (request.prefix.clone(), found.len());
        return Err(AdminError::AmbiguousSeries { prefix, count });
    }
    found.pop().ok_or_else(|| AdminError::UnknownSeries {
        tenant: request.tenant.clone(),
        counter: counter_named(request),
    })
}

/// Writes the counter forward to `to`: `true` once written. The row is locked and the rule
/// checked already, so the statement's own `current < $4` refuses nothing; if it ever did, it
/// writes nothing and this is `false`.
///
/// # Errors
/// [`AdminError::Database`].
async fn move_forward(
    conn: &mut PgConnection,
    (tenant, counter, to): (TenantId, &SeriesCounter, i64),
) -> Result<bool, AdminError> {
    let moved: Option<i64> = sqlx::query_scalar(MOVE_FORWARD)
        .bind(tenant.0)
        .bind(&counter.series)
        .bind(&counter.prefix)
        .bind(to)
        .fetch_optional(&mut *conn)
        .await
        .map_err(AdminError::database("setting the numbering series counter"))?;
    Ok(moved.is_some())
}

/// How an error names the counter looked for.
fn counter_named(request: &SeriesSetRequest) -> String {
    match &request.series {
        Some(series) => format!("the prefix {:?} of the series {series:?}", request.prefix),
        None => format!("the prefix {:?}", request.prefix),
    }
}
