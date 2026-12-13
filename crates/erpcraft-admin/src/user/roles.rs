// SPDX-License-Identifier: AGPL-3.0-only
//! A new user's tenant and roles, looked up by name, and the roles given to them: rows of
//! `user__roles` (Frappe's Has Role), numbered from 1 in the order given. `All` needs no row: the
//! permission checks give it to every enabled user.

use erpcraft_auth::{TenantId, UserId};
use sqlx::PgConnection;

use crate::cli::NewAdminUser;
use crate::error::AdminError;
use crate::tenant::find_tenant;

/// Role `$2` of tenant `$1`: its id and whether it is disabled, its row locked `FOR SHARE` until
/// the transaction ends. That lock conflicts with every `UPDATE` and `DELETE` of the row, so the
/// role cannot be disabled, renamed or removed between this check and the commit of the grant;
/// `FOR KEY SHARE` (what the foreign key takes) would let `disabled` change. The owner role,
/// which runs this, owns the table, so it holds the `UPDATE` privilege the lock needs.
const FIND_ROLE: &str =
    "SELECT id, disabled FROM \"role\" WHERE tenant_id = $1 AND role_name = $2 FOR SHARE";

/// Gives user `$2` of tenant `$1` role `$4` as row `$3`.
const GRANT_ROLE: &str =
    "INSERT INTO user__roles (tenant_id, parent, idx, \"role\") VALUES ($1, $2, $3, $4)";

/// The tenant and the roles' ids, in the order given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Targets {
    pub(crate) tenant: TenantId,
    pub(crate) roles: Vec<i64>,
}

/// Finds `new`'s tenant and roles on `conn` (acting as the owner).
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::UnknownRole`], [`AdminError::RoleDisabled`] or
/// [`AdminError::Database`].
pub(crate) async fn find_targets(
    conn: &mut PgConnection,
    new: &NewAdminUser,
) -> Result<Targets, AdminError> {
    let tenant = find_tenant(conn, &new.tenant).await?;
    let mut roles = Vec::with_capacity(new.roles.len());
    for role in &new.roles {
        let found: Option<(i64, bool)> = sqlx::query_as(FIND_ROLE)
            .bind(tenant)
            .bind(role)
            .fetch_optional(&mut *conn)
            .await
            .map_err(AdminError::database("finding the roles"))?;
        match found {
            None => return Err(AdminError::UnknownRole(role.clone())),
            Some((_, true)) => return Err(AdminError::RoleDisabled(role.clone())),
            Some((id, false)) => roles.push(id),
        }
    }
    Ok(Targets { tenant: TenantId(tenant), roles })
}

/// Gives `user` of `tenant` the `roles`, on `conn` (the caller's transaction).
///
/// # Errors
/// [`AdminError::Database`].
pub(crate) async fn grant_roles(
    conn: &mut PgConnection,
    (tenant, user): (TenantId, UserId),
    roles: &[i64],
) -> Result<(), AdminError> {
    for (idx, role) in (1_i32..).zip(roles) {
        sqlx::query(GRANT_ROLE)
            .bind(tenant.0)
            .bind(user.0)
            .bind(idx)
            .bind(role)
            .execute(&mut *conn)
            .await
            .map_err(AdminError::database("giving the roles"))?;
    }
    Ok(())
}
