// SPDX-License-Identifier: AGPL-3.0-only
//! Opening transactions the way the API uses them: writes at `SERIALIZABLE`, reads in a
//! read-only snapshot, each acting for one tenant; and the wait before a write that lost a
//! serialization race runs again.
//!
//! The isolation level comes first, since it must precede any query, then the tenant
//! (`erpcraft_auth::set_tenant`): under row-level security (#21) the transaction sees and writes
//! only that tenant's rows. The setting is local to the transaction, so the pooled connection
//! carries nothing of it into the next request.

use std::time::Duration;

use erpcraft_auth::{TenantId, set_tenant};
use sqlx::postgres::PgPool;
use sqlx::{Postgres, Transaction};

use crate::config::RetryPolicy;

/// The first statement of every write's transaction.
const SERIALIZABLE: &str = "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE";

/// The first statement of every read's transaction: one snapshot for all the store's queries,
/// and no way to write.
const READ_ONLY: &str = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY";

/// A transaction at `SERIALIZABLE`, acting for `tenant`.
///
/// # Errors
/// The database's error.
pub(crate) async fn begin_serializable(
    pool: &PgPool,
    tenant: TenantId,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    begin_at(pool, SERIALIZABLE, tenant).await
}

/// A read-only transaction with one snapshot, acting for `tenant`.
///
/// # Errors
/// The database's error.
pub(crate) async fn begin_read_only(
    pool: &PgPool,
    tenant: TenantId,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    begin_at(pool, READ_ONLY, tenant).await
}

/// A transaction whose first statement is `isolation`, then the tenant.
async fn begin_at(
    pool: &PgPool,
    isolation: &'static str,
    tenant: TenantId,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(isolation).execute(&mut *tx).await?;
    set_tenant(&mut tx, tenant).await?;
    Ok(tx)
}

/// The wait before retry number `retry`: the policy's delay plus random jitter of up to as much
/// again, or `None` when every attempt has been made. Without randomness, no jitter.
pub(crate) fn retry_delay(policy: &RetryPolicy, retry: u32) -> Option<Duration> {
    let base = policy.base_delay(retry)?;
    let base_ms = u64::try_from(base.as_millis()).unwrap_or(u64::MAX);
    let mut bytes = [0_u8; 8];
    let jitter_ms = match getrandom::fill(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes).checked_rem(base_ms.saturating_add(1)).unwrap_or(0),
        Err(_) => 0,
    };
    Some(Duration::from_millis(base_ms.saturating_add(jitter_ms)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_stays_within_the_base_delay_again() {
        let policy = RetryPolicy::default();
        for _ in 0..100 {
            let delay = retry_delay(&policy, 1).unwrap().as_millis();
            assert!((20..=40).contains(&delay), "{delay}");
        }
        assert_eq!(retry_delay(&policy, policy.attempts), None);
    }
}
