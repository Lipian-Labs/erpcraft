// SPDX-License-Identifier: AGPL-3.0-only
//! An existing user, found by their tenant's name and their email, as `user create` names them.
//!
//! The row is locked `FOR NO KEY UPDATE`, the lock erpcraft-auth's `set_password_on` and a
//! sign-in's re-check take, until the transaction ends: what is read here (whether the user is
//! enabled) still holds when the change and its audit row are written, and two runs on one user
//! go one after the other. The owner role, which runs this, owns the table, so it holds the
//! `UPDATE` privilege the lock needs.

use erpcraft_auth::user::Email;
use erpcraft_auth::{AuthError, TenantId, UserId};
use sqlx::PgConnection;

use crate::cli::UserRef;
use crate::error::AdminError;
use crate::tenant::find_tenant;

/// The id of the user of tenant `$1` with email `$2`, and whether they are enabled.
const FIND_USER: &str =
    "SELECT id, enabled FROM \"user\" WHERE tenant_id = $1 AND email = $2 FOR NO KEY UPDATE";

/// A user a command named, as its result line shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserAccount {
    /// Their id.
    pub id: i64,
    /// Their email as stored (trimmed and lower-cased).
    pub email: String,
    /// Their tenant's id.
    pub tenant_id: i64,
}

/// A user found in the database, their row locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) tenant: TenantId,
    pub(crate) user: UserId,
    pub(crate) is_enabled: bool,
}

impl Found {
    /// The user as a result line shows them.
    pub(crate) fn account(&self, email: &Email) -> UserAccount {
        UserAccount { id: self.user.0, email: email.as_str().to_owned(), tenant_id: self.tenant.0 }
    }
}

/// The email as users are stored by: trimmed and lower-cased.
///
/// # Errors
/// [`AdminError::Auth`] for text that is not shaped like an address.
pub(crate) fn parse_email(typed: &str) -> Result<Email, AdminError> {
    Email::parse(typed).map_err(|error| AdminError::Auth(AuthError::InvalidUser(error)))
}

/// Finds the user `named` names, whose email reads `email`, on `conn` (acting as the owner, in a
/// transaction), and locks their row.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::UnknownUser`] or [`AdminError::Database`].
pub(crate) async fn find_user(
    conn: &mut PgConnection,
    (named, email): (&UserRef, &Email),
) -> Result<Found, AdminError> {
    let tenant = find_tenant(conn, &named.tenant).await?;
    let found: Option<(i64, bool)> = sqlx::query_as(FIND_USER)
        .bind(tenant)
        .bind(email.as_str())
        .fetch_optional(conn)
        .await
        .map_err(AdminError::database("finding the user"))?;
    match found {
        Some((id, is_enabled)) => {
            Ok(Found { tenant: TenantId(tenant), user: UserId(id), is_enabled })
        }
        None => Err(AdminError::UnknownUser {
            tenant: named.tenant.clone(),
            email: email.as_str().to_owned(),
        }),
    }
}
