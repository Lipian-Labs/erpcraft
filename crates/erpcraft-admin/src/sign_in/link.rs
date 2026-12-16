// SPDX-License-Identifier: AGPL-3.0-only
//! Opening linking for a user, or for every user with no link, and removing a user's link. The
//! link itself is made by the user's own first sign-in through the provider, while the window is
//! open. With the user's name in the directory given, the directory is asked for that account first
//! and the window is for it alone, so nobody else can take the user over by giving their own entry
//! the user's `mail`. Each is one transaction as `erpcraft_owner`, with one security
//! event for each user.

use std::time::Duration;

use erpcraft_audit::SignInChange;
use erpcraft_auth::clock::Timestamp;
use erpcraft_auth::{AccountAt, AuthError, TenantId, UserId};
use sqlx::PgConnection;

use super::directory::{DirectoryAccount, find_account};
use super::directory_user::user_of;
use super::shared::{audit, begin_in, commit, ready_service};
use crate::cli::{OpenLinkRequest, UserRef};
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::begin_as_owner;
use crate::user::{Switched, find_user, parse_email};

const HOURS_PER_DAY: u64 = 24;

/// What `sign-in-link open` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedLinks {
    /// The users linking is open for now.
    pub users: Vec<UserId>,
    /// When it closes.
    pub expires_at: Timestamp,
}

/// Opens linking as `request` asks.
///
/// # Errors
/// [`AdminError::Auth`] (the tenant has no provider, the user is linked already, an email that is
/// not one), [`AdminError::DirectoryAccountNotFound`], [`AdminError::DirectoryAccountMismatch`],
/// [`AdminError::DirectoryChanged`] and
/// what `check_directory` refuses when an account is named,
/// [`AdminError::UnknownTenant`], [`AdminError::UnknownUser`], [`AdminError::Audit`],
/// what the set-up check refuses, or [`AdminError::Database`].
pub async fn open_links(
    admin: &Admin,
    request: &OpenLinkRequest,
) -> Result<OpenedLinks, AdminError> {
    let lifetime = Duration::from_hours(HOURS_PER_DAY.saturating_mul(u64::from(request.days)));
    let auth = ready_service(admin).await?;
    // Asked before the transaction, so no lock is held meanwhile.
    let account = match &request.directory_user {
        Some(name) => Some(find_account(admin, (&request.tenant, name)).await?),
        None => None,
    };
    let (mut tx, tenant) = begin_in(admin, &request.tenant).await?;
    let opened = match &request.email {
        Some(typed) => {
            let email = parse_email(typed)?;
            let named = UserRef { tenant: request.tenant.clone(), email: typed.clone() };
            let user = find_user(&mut tx, (&named, &email)).await?.user;
            let opened = match &account {
                Some(account) => {
                    ensure_goes_with(&mut tx, (tenant, user), account).await?;
                    let at = AccountAt { provider: &account.provider, subject: &account.subject };
                    auth.open_provider_link_for_account_on(&mut tx, (tenant, user, at), lifetime)
                        .await
                }
                None => auth.open_provider_link_on(&mut tx, (tenant, user), lifetime).await,
            };
            opened.map(|expires_at| (vec![user], expires_at))
        }
        None => auth.open_provider_link_for_all_on(&mut tx, tenant, lifetime).await,
    };
    let (users, expires_at) = opened.map_err(|error| match error {
        AuthError::NoSignInProvider if account.is_some() => AdminError::DirectoryChanged,
        error => AdminError::Auth(error),
    })?;
    for user in &users {
        audit(&mut tx, admin, (tenant, SignInChange::LinkOpened(*user))).await?;
    }
    commit(tx).await?;
    Ok(OpenedLinks { users, expires_at })
}

/// Makes sure a sign-in with `account` would be `user`'s: opening linking for another would leave
/// a window nobody could use, or hide a mistake in the name.
async fn ensure_goes_with(
    conn: &mut PgConnection,
    (tenant, user): (TenantId, UserId),
    account: &DirectoryAccount,
) -> Result<(), AdminError> {
    let found = user_of(conn, (tenant, &account.provider.issuer), &account.lookup).await?;
    if found.is_some_and(|found| found.id == user.0) {
        return Ok(());
    }
    Err(AdminError::DirectoryAccountMismatch)
}

/// Removes the link of the user `named` names, closes their window and ends the sessions they
/// started through the provider. `changed` is `false` when they had neither, and nothing was
/// written.
///
/// # Errors
/// [`AdminError::Auth`], [`AdminError::UnknownTenant`], [`AdminError::UnknownUser`],
/// [`AdminError::Audit`], what the set-up check refuses, or [`AdminError::Database`].
pub async fn remove_link(admin: &Admin, named: &UserRef) -> Result<Switched, AdminError> {
    let email = parse_email(&named.email)?;
    let auth = ready_service(admin).await?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let found = find_user(&mut tx, (named, &email)).await?;
    let target = (found.tenant, found.user);
    let removed = auth.remove_provider_link_on(&mut tx, target).await.map_err(AdminError::Auth)?;
    let changed = removed.had_link || removed.had_window;
    if changed {
        let change = SignInChange::LinkRemoved(found.user);
        audit(&mut tx, admin, (found.tenant, change)).await?;
    }
    commit(tx).await?;
    Ok(Switched { user: found.account(&email), changed })
}
