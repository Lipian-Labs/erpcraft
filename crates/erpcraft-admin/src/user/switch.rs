// SPDX-License-Identifier: AGPL-3.0-only
//! `user disable` and `user enable`: one transaction, acting as `erpcraft_owner`, that finds the
//! user (their row locked), changes `enabled` through erpcraft-auth and writes the audit row.
//!
//! - Disabling goes through erpcraft-auth's `disable_user_on`, which revokes every open session
//!   of the user in the same statement run: the flag, the revocation and the audit row commit
//!   together or not at all. A disabled user cannot sign in: sign-in checks the password first
//!   and then answers a disabled user exactly as a wrong password (erpcraft-auth's
//!   `sign_in/flow.rs`), so nobody learns the account exists.
//! - Enabling goes through `enable_user_on`: the flag only. The password the user had signs in
//!   again; the sessions the disable revoked stay revoked.
//! - A user who is already what the command asks for is left alone: nothing is written, no audit
//!   row either (nothing changed), and the result says so. A disabled user has no open session
//!   to end: the disable revoked them, and none starts while they are disabled.
//! - A user the tenant does not have is refused naming the tenant and the user; a tenant that
//!   does not exist is refused naming the tenant, before any user is looked for.

use std::sync::Arc;

use erpcraft_auth::AuthService;
use erpcraft_auth::clock::SystemClock;

use super::audit::audit_enabled;
use super::find::{UserAccount, find_user, parse_email};
use crate::cli::UserRef;
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::{begin_as_owner, check_set_up};

/// What `user disable` or `user enable` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switched {
    /// The user.
    pub user: UserAccount,
    /// `false` when they were already what the command asked for, and nothing was written.
    pub changed: bool,
}

/// Disables the user `named` names and ends their open sessions.
///
/// # Errors
/// [`AdminError::Auth`] (an email that is not one), [`AdminError::UnknownTenant`],
/// [`AdminError::UnknownUser`], [`AdminError::Audit`], what the set-up check refuses, or
/// [`AdminError::Database`].
pub async fn disable_user(admin: &Admin, named: &UserRef) -> Result<Switched, AdminError> {
    set_enabled(admin, named, false).await
}

/// Enables the user `named` names again.
///
/// # Errors
/// As [`disable_user`].
pub async fn enable_user(admin: &Admin, named: &UserRef) -> Result<Switched, AdminError> {
    set_enabled(admin, named, true).await
}

/// The one transaction that makes the user enabled or not, and writes the audit row.
async fn set_enabled(
    admin: &Admin,
    named: &UserRef,
    is_enabled: bool,
) -> Result<Switched, AdminError> {
    let email = parse_email(&named.email)?;
    check_set_up(&admin.pool).await?;
    let clock = Arc::new(SystemClock);
    let auth = AuthService::new(admin.pool.clone(), clock).map_err(AdminError::Auth)?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let found = find_user(&mut tx, (named, &email)).await?;
    let user = found.account(&email);
    if found.is_enabled == is_enabled {
        tx.rollback().await.map_err(AdminError::database("rolling back"))?;
        return Ok(Switched { user, changed: false });
    }
    let target = (found.tenant, found.user);
    let switched = if is_enabled {
        auth.enable_user_on(&mut tx, target).await
    } else {
        auth.disable_user_on(&mut tx, target).await
    };
    switched.map_err(AdminError::Auth)?;
    audit_enabled(&mut tx, &admin.operator, (target, email.as_str(), is_enabled)).await?;
    tx.commit().await.map_err(AdminError::database("committing the change"))?;
    Ok(Switched { user, changed: true })
}
