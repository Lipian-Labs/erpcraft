// SPDX-License-Identifier: AGPL-3.0-only
//! What the commands of this folder share: erpcraft-auth's service, a transaction as the owner
//! with the tenant found in it, and the security event of a change.

use std::sync::Arc;

use erpcraft_audit::{SignInChange, record_sign_in_change_by_operator};
use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::{AuthService, TenantId};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::{begin_as_owner, check_set_up};
use crate::tenant::find_tenant;

/// The service, once the database is known to be set up.
///
/// # Errors
/// What the set-up check refuses, [`AdminError::Auth`] or [`AdminError::Database`].
pub(super) async fn ready_service(admin: &Admin) -> Result<AuthService, AdminError> {
    check_set_up(&admin.pool).await?;
    AuthService::new(admin.pool.clone(), Arc::new(SystemClock)).map_err(AdminError::Auth)
}

/// A transaction as the owner, and the tenant named `tenant`.
///
/// # Errors
/// [`AdminError::UnknownTenant`] or [`AdminError::Database`].
pub(super) async fn begin_in(
    admin: &Admin,
    tenant: &str,
) -> Result<(Transaction<'static, Postgres>, TenantId), AdminError> {
    let mut tx = begin_as_owner(&admin.pool).await?;
    let tenant = TenantId(find_tenant(&mut tx, tenant).await?);
    Ok((tx, tenant))
}

/// Writes the security event of `change` in `tenant`, on the transaction that made it.
///
/// # Errors
/// [`AdminError::Audit`].
pub(super) async fn audit(
    conn: &mut PgConnection,
    admin: &Admin,
    change: (TenantId, SignInChange<'_>),
) -> Result<(), AdminError> {
    record_sign_in_change_by_operator(conn, change, &admin.operator)
        .await
        .map_err(AdminError::Audit)
}

/// Commits `tx`.
///
/// # Errors
/// [`AdminError::Database`].
pub(super) async fn commit(tx: Transaction<'static, Postgres>) -> Result<(), AdminError> {
    tx.commit().await.map_err(AdminError::database("committing the change"))
}
