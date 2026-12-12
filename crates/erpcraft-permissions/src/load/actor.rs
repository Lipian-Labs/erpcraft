// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py,
// frappe/core/doctype/user_permission/user_permission.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Loading who asks: the user's roles (Frappe's `get_roles`, from Has Role) and user
//! permissions (`get_user_permissions`), in two queries.
//!
//! An unknown user (no such id in the tenant) acts with no roles, like a disabled one, so every
//! decision refuses them. The roles go through `UserRoles::new`, which drops disabled roles and
//! gives `All` to an enabled user. Frappe adds the descendants of an allowed record of a tree
//! record type (`hide_descendants`); ERPCraft has no tree record types yet, so it adds none.

use erpcraft_auth::Principal;
use erpcraft_core::permissions::{Actor, Applicability, AssignedRole, UserPermission, UserRoles};
use sqlx::PgConnection;

use crate::error::PermissionError;

/// The user's enabled flag, with one row per role given to them (or one row with no role).
const USER_ROLES: &str = "SELECT u.enabled, r.name, r.disabled \
       FROM \"user\" AS u \
       LEFT JOIN user__roles AS h ON h.tenant_id = u.tenant_id AND h.parent = u.id \
       LEFT JOIN \"role\" AS r ON r.tenant_id = h.tenant_id AND r.id = h.\"role\" \
      WHERE u.tenant_id = $1 AND u.id = $2";

/// The user's user permissions, on every record type (links to any of them may matter).
const USER_PERMISSIONS: &str = "SELECT allow, for_value, applicable_for \
       FROM user_permission \
      WHERE tenant_id = $1 AND \"user\" = $2";

/// The roles and user permissions of the user `principal` speaks for.
///
/// # Errors
/// [`PermissionError::Database`].
pub(crate) async fn load_actor(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Actor, PermissionError> {
    let roles = load_roles(conn, principal).await?;
    let user_permissions = load_user_permissions(conn, principal).await?;
    Ok(Actor { user_id: principal.user_id.0, roles, user_permissions })
}

async fn load_roles(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<UserRoles, PermissionError> {
    let rows: Vec<(bool, Option<String>, Option<bool>)> = sqlx::query_as(USER_ROLES)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_all(conn)
        .await?;
    let user_enabled = rows.first().is_some_and(|(enabled, _, _)| *enabled);
    // A role row is always found with its `disabled` flag; a missing one counts as disabled.
    let assigned = rows.into_iter().filter_map(|(_, name, disabled)| {
        name.map(|name| AssignedRole { name, disabled: disabled.unwrap_or(true) })
    });
    Ok(UserRoles::new(user_enabled, assigned))
}

/// The user permissions of the user `principal` speaks for, on every record type.
///
/// # Errors
/// [`PermissionError::Database`].
pub(crate) async fn load_user_permissions(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Vec<UserPermission>, PermissionError> {
    let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(USER_PERMISSIONS)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_all(conn)
        .await?;
    let permissions = rows
        .into_iter()
        .map(|(allow, for_value, applicable_for)| UserPermission {
            allow,
            for_value,
            applicable: applicable_for.map_or(Applicability::AllRecordTypes, Applicability::Only),
        })
        .collect();
    Ok(permissions)
}
