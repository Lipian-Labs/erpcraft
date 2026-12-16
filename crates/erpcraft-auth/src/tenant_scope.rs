// SPDX-License-Identifier: AGPL-3.0-only
//! The tenant a transaction acts for (#21): Postgres's row-level security shows the application
//! role (`erpcraft_app`) a per-tenant row only when the transaction has set `erpcraft.tenant_id`
//! to that row's tenant, and lets it write only such rows. With no tenant set it sees and writes
//! nothing (fail closed).
//!
//! The setting is always local to one transaction (`set_config(…, true)`), never to the
//! connection: a pooled connection would otherwise carry one request's tenant into the next.
//! Postgres forgets it at commit or rollback. It guards against a query that forgets its tenant
//! or names the wrong one, behind the `WHERE tenant_id = …` every query keeps; it does not guard
//! against someone who can run any SQL they like as `erpcraft_app`, who could set it themselves.
//!
//! The policies and the functions that check the setting are in `erpcraft-db`'s
//! `migrations/20261227090000_tenant_isolation.sql`.

use sqlx::postgres::PgPool;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::ids::TenantId;

/// Sets the tenant for the rest of the current transaction.
///
/// Useless outside a transaction: in autocommit the setting ends with this very statement. A
/// transaction that needs `SET TRANSACTION ISOLATION LEVEL …` must run that first, since this is
/// a query.
///
/// # Errors
/// The database's error.
pub async fn set_tenant(conn: &mut PgConnection, tenant: TenantId) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('erpcraft.tenant_id', $1::bigint::text, true)")
        .bind(tenant.0)
        .execute(conn)
        .await?;
    Ok(())
}

/// Begins a transaction (at the connection's default isolation, `READ COMMITTED` unless the
/// server says otherwise) that acts for `tenant`.
///
/// # Errors
/// The database's error; the transaction is rolled back if setting the tenant fails.
pub async fn begin_for_tenant(
    pool: &PgPool,
    tenant: TenantId,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    set_tenant(&mut *tx, tenant).await?;
    Ok(tx)
}
