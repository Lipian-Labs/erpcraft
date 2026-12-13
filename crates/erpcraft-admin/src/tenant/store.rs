// SPDX-License-Identifier: AGPL-3.0-only
//! Creating and listing tenants, as `erpcraft_owner`. A tenant is one row of `tenants`; the
//! triggers on that table give it everything else it needs in the same transaction: its ISO
//! currencies and countries, its settings row, the standard roles (System Manager, All) and the
//! default permission rules. Companies are made later, by its users.

use sqlx::postgres::PgPool;
use sqlx::{FromRow, PgConnection};

use super::name::check_tenant_name;
use crate::error::AdminError;
use crate::owner::{begin_as_owner, check_set_up};

/// Inserts a tenant unless one has the name (`tenants.name` is unique). `ON CONFLICT` waits for
/// a concurrent insert of the same name and then inserts nothing, so two runs at once make one.
const INSERT_TENANT: &str =
    "INSERT INTO tenants (name) VALUES ($1) ON CONFLICT (name) DO NOTHING RETURNING id";

/// Every tenant, by id.
const LIST_TENANTS: &str = "SELECT id, name FROM tenants ORDER BY id";

/// The id of the tenant named `$1`.
const FIND_TENANT: &str = "SELECT id FROM tenants WHERE name = $1";

/// A tenant.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Tenant {
    /// Its id.
    pub id: i64,
    /// Its name.
    pub name: String,
}

/// Creates the tenant `name`.
///
/// # Errors
/// [`AdminError::InvalidTenantName`], [`AdminError::TenantExists`] (nothing changed), what
/// [`check_set_up`] refuses, or [`AdminError::Database`].
pub async fn create_tenant(pool: &PgPool, name: &str) -> Result<Tenant, AdminError> {
    check_tenant_name(name)?;
    check_set_up(pool).await?;
    let mut tx = begin_as_owner(pool).await?;
    let inserted: Option<i64> = sqlx::query_scalar(INSERT_TENANT)
        .bind(name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(AdminError::database("creating the tenant"))?;
    let Some(id) = inserted else {
        tx.rollback().await.map_err(AdminError::database("rolling back"))?;
        return Err(AdminError::TenantExists(name.to_owned()));
    };
    tx.commit().await.map_err(AdminError::database("committing the tenant"))?;
    Ok(Tenant { id, name: name.to_owned() })
}

/// Every tenant, by id.
///
/// # Errors
/// What [`check_set_up`] refuses, or [`AdminError::Database`].
pub async fn list_tenants(pool: &PgPool) -> Result<Vec<Tenant>, AdminError> {
    check_set_up(pool).await?;
    let mut tx = begin_as_owner(pool).await?;
    let tenants = sqlx::query_as(LIST_TENANTS)
        .fetch_all(&mut *tx)
        .await
        .map_err(AdminError::database("listing the tenants"))?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    Ok(tenants)
}

/// The id of the tenant named `name`, read on `conn` (acting as the owner).
///
/// # Errors
/// [`AdminError::UnknownTenant`] or [`AdminError::Database`].
pub(crate) async fn find_tenant(conn: &mut PgConnection, name: &str) -> Result<i64, AdminError> {
    let found: Option<i64> = sqlx::query_scalar(FIND_TENANT)
        .bind(name)
        .fetch_optional(conn)
        .await
        .map_err(AdminError::database("finding the tenant"))?;
    found.ok_or_else(|| AdminError::UnknownTenant(name.to_owned()))
}
