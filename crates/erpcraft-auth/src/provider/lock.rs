// SPDX-License-Identifier: AGPL-3.0-only
//! The tenant's provider row, share-locked: what every step that starts a session, or leads to
//! one, reads the issuer and the password rule under.
//!
//! The lock (`lock_sign_in_provider`, in the migration) holds until the caller's transaction ends.
//! Turning passwords off, changing the provider and removing it update or delete that row first
//! and revoke sessions after, so they wait for a sign-in under way and then revoke its session;
//! a sign-in that waited for them reads the row as they left it. A tenant with no provider has no
//! such row: the same function locks the tenant's own row too, which its first provider waits for.
//! The user's row is always locked before these, and so are the advisory locks of a sign-in's name
//! and address.

use sqlx::PgConnection;

use crate::error::AuthError;
use crate::ids::{Principal, TenantId};

/// Tenant `$1`'s issuer and whether everybody may use a password, the row share-locked.
const LOCK_PROVIDER: &str =
    "SELECT p.issuer, p.password_sign_in FROM lock_sign_in_provider($1) AS p";

/// Whether user `$2` of tenant `$1` is one of its local administrators.
const IS_LOCAL_ADMIN: &str = "SELECT EXISTS ( \
         SELECT FROM local_administrators WHERE tenant_id = $1 AND user_id = $2)";

/// What a sign-in needs of the tenant's provider.
#[derive(Debug)]
pub(crate) struct LockedProvider {
    pub(super) issuer: String,
    pub(super) password_sign_in: bool,
}

/// `tenant`'s provider, its row share-locked until the caller's transaction ends; `None` when it
/// has none.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn lock_provider(
    conn: &mut PgConnection,
    tenant: TenantId,
) -> Result<Option<LockedProvider>, AuthError> {
    let row: Option<(String, bool)> =
        sqlx::query_as(LOCK_PROVIDER).bind(tenant.0).fetch_optional(conn).await?;
    Ok(row.map(|(issuer, password_sign_in)| LockedProvider { issuer, password_sign_in }))
}

/// Whether `principal` may sign in with a password, the rule locked until the caller's
/// transaction ends: everybody, unless the tenant turned that off, and then only its local
/// administrators.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn may_use_password(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<bool, AuthError> {
    let provider = lock_provider(&mut *conn, principal.tenant_id).await?;
    if provider.is_none_or(|provider| provider.password_sign_in) {
        return Ok(true);
    }
    let is_local_admin: bool = sqlx::query_scalar(IS_LOCAL_ADMIN)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_one(conn)
        .await?;
    Ok(is_local_admin)
}
