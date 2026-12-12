// SPDX-License-Identifier: AGPL-3.0-only
//! One run of the clean-up: expired idempotency keys, then old rate-limit windows, each deleted
//! in batches of at most [`CleanupConfig::batch_size`] rows, one statement (its own
//! transaction) per batch, until a batch comes back short or [`CleanupConfig::max_batches`]
//! have run.
//!
//! Postgres has no `DELETE ... LIMIT`, so each statement picks its rows in a sub-select ordered
//! by the clean-up index and limited, and deletes them by primary key. A key that a new request
//! takes over between the pick and the delete (its `expires_at` moved forward) is kept: the
//! delete checks `expires_at` again on the row it locks.

use sqlx::postgres::PgPool;
use thiserror::Error;

use crate::config::CleanupConfig;

/// Deletes up to `$1` expired idempotency keys, oldest expiry first.
const DELETE_EXPIRED_KEYS: &str = "DELETE FROM api_idempotency_keys AS k \
     USING (SELECT tenant_id, user_id, idempotency_key \
              FROM api_idempotency_keys \
             WHERE expires_at <= now() \
             ORDER BY expires_at \
             LIMIT $1) AS old \
     WHERE k.tenant_id = old.tenant_id \
       AND k.user_id = old.user_id \
       AND k.idempotency_key = old.idempotency_key \
       AND k.expires_at <= now()";

/// Deletes up to `$1` rate-limit windows that started more than `$2` seconds ago, oldest first.
const DELETE_OLD_WINDOWS: &str = "DELETE FROM api_rate_limits AS r \
     USING (SELECT bucket, window_start \
              FROM api_rate_limits \
             WHERE window_start < now() - $2::bigint * interval '1 second' \
             ORDER BY window_start \
             LIMIT $1) AS old \
     WHERE r.bucket = old.bucket \
       AND r.window_start = old.window_start";

/// Which table a sweep cleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sweep {
    /// `api_idempotency_keys`, rows past their expiry.
    IdempotencyKeys,
    /// `api_rate_limits`, windows older than the retention.
    RateLimitWindows,
}

/// Why a run stopped. The rows deleted before the failure stay deleted (each batch commits on
/// its own); the next run carries on.
#[derive(Debug, Error)]
pub(crate) enum CleanupError {
    /// Deleting expired idempotency keys failed.
    #[error("expired idempotency keys could not be deleted")]
    IdempotencyKeys(#[source] sqlx::Error),
    /// Deleting old rate-limit windows failed.
    #[error("old rate-limit windows could not be deleted")]
    RateLimitWindows(#[source] sqlx::Error),
}

impl CleanupError {
    /// `true` when the pool is closed: the server is stopping, and the job ends.
    pub(crate) fn is_pool_closed(&self) -> bool {
        let (Self::IdempotencyKeys(error) | Self::RateLimitWindows(error)) = self;
        matches!(error, sqlx::Error::PoolClosed)
    }
}

/// What one run deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Swept {
    /// Expired idempotency keys.
    pub(crate) keys: u64,
    /// Old rate-limit windows.
    pub(crate) windows: u64,
}

/// One run: both tables, in batches.
///
/// # Errors
/// [`CleanupError`] naming the table whose delete failed.
pub(crate) async fn run_once(pool: &PgPool, config: &CleanupConfig) -> Result<Swept, CleanupError> {
    let keys = sweep(pool, Sweep::IdempotencyKeys, config).await;
    let keys = keys.map_err(CleanupError::IdempotencyKeys)?;
    let windows = sweep(pool, Sweep::RateLimitWindows, config).await;
    let windows = windows.map_err(CleanupError::RateLimitWindows)?;
    Ok(Swept { keys, windows })
}

/// Deletes from one table batch by batch; returns how many rows went.
async fn sweep(pool: &PgPool, table: Sweep, config: &CleanupConfig) -> Result<u64, sqlx::Error> {
    let batch_size = u64::from(config.batch_size.max(1));
    let mut deleted: u64 = 0;
    for _ in 0..config.max_batches.max(1) {
        let batch = delete_batch(pool, table, config).await?;
        deleted = deleted.saturating_add(batch);
        if batch < batch_size {
            break;
        }
    }
    Ok(deleted)
}

/// One delete statement on the table `sweep` names; returns how many rows it removed.
async fn delete_batch(
    pool: &PgPool,
    sweep: Sweep,
    config: &CleanupConfig,
) -> Result<u64, sqlx::Error> {
    let limit = i64::from(config.batch_size.max(1));
    let query = match sweep {
        Sweep::IdempotencyKeys => sqlx::query(DELETE_EXPIRED_KEYS).bind(limit),
        Sweep::RateLimitWindows => {
            sqlx::query(DELETE_OLD_WINDOWS).bind(limit).bind(retention_secs(config))
        }
    };
    Ok(query.execute(pool).await?.rows_affected())
}

/// The rate-limit retention in whole seconds, as the statement binds it.
fn retention_secs(config: &CleanupConfig) -> i64 {
    i64::try_from(config.rate_limit_retention.as_secs()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_retention_is_bound_in_seconds_and_never_overflows() {
        let config = CleanupConfig::default();
        assert_eq!(retention_secs(&config), 3600);
        let forever = CleanupConfig { rate_limit_retention: Duration::MAX, ..config };
        assert_eq!(retention_secs(&forever), i64::MAX);
    }

    #[test]
    fn only_a_closed_pool_ends_the_job() {
        assert!(CleanupError::IdempotencyKeys(sqlx::Error::PoolClosed).is_pool_closed());
        assert!(!CleanupError::RateLimitWindows(sqlx::Error::PoolTimedOut).is_pool_closed());
    }
}
