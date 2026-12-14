// SPDX-License-Identifier: AGPL-3.0-only
//! `user reset-password`: a new password for an existing user, read, checked and hashed exactly
//! as `user create` does it.
//!
//! - The tenant and the user are looked up first, so nobody types a password for a command that
//!   was going to fail.
//! - The password comes from the terminal without echo, twice, or from the first line of
//!   standard input (`crate::password`): never an argument or the environment. erpcraft-auth's
//!   `prepare_password` applies the server's policy and hashes it (argon2id) before the
//!   transaction starts, so no lock is held while argon2 runs.
//! - One transaction, acting as `erpcraft_owner`, finds the user again (their row locked),
//!   stores the hash and revokes every open session of the user (`set_password_on` does both)
//!   and writes the security event: all of it commits, or nothing does.
//! - A disabled user gets the new password and stays disabled.

use std::sync::Arc;

use erpcraft_auth::AuthService;
use erpcraft_auth::clock::SystemClock;

use super::audit::audit_password_set;
use super::find::{UserAccount, find_user, parse_email};
use crate::cli::UserRef;
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::{begin_as_owner, check_set_up};
use crate::password::{Terminal, read_new_password};

/// Sets a new password, read from `terminal`, for the user `named` names, and ends their open
/// sessions.
///
/// # Errors
/// [`AdminError::Auth`] (an email that is not one, a refused password),
/// [`AdminError::UnknownTenant`], [`AdminError::UnknownUser`], [`AdminError::UserReplaced`]
/// (the account changed while the password was typed), [`AdminError::Password`],
/// [`AdminError::Audit`], what the set-up check refuses, or [`AdminError::Database`].
pub async fn reset_password(
    admin: &Admin,
    named: &UserRef,
    terminal: &mut dyn Terminal,
) -> Result<UserAccount, AdminError> {
    let email = parse_email(&named.email)?;
    check_set_up(&admin.pool).await?;
    let mut lookup = begin_as_owner(&admin.pool).await?;
    let checked = find_user(&mut lookup, (named, &email)).await?;
    lookup.rollback().await.map_err(AdminError::database("rolling back"))?;

    let password = read_new_password(terminal)?;
    let clock = Arc::new(SystemClock);
    let auth = AuthService::new(admin.pool.clone(), clock).map_err(AdminError::Auth)?;
    let prepared = auth.prepare_password(password).await.map_err(AdminError::Auth)?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let found = find_user(&mut tx, (named, &email)).await?;
    let target = (found.tenant, found.user);
    // The password was typed for the account checked before the prompt: another account that
    // took its tenant and email since is not given it.
    if (checked.tenant.0, checked.user.0) != (found.tenant.0, found.user.0) {
        let (tenant, email) = (named.tenant.clone(), email.as_str().to_owned());
        return Err(AdminError::UserReplaced { tenant, email });
    }
    auth.set_password_on(&mut tx, target, &prepared).await.map_err(AdminError::Auth)?;
    audit_password_set(&mut tx, &admin.operator, target).await?;
    tx.commit().await.map_err(AdminError::database("committing the password"))?;
    Ok(found.account(&email))
}
