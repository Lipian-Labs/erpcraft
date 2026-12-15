// SPDX-License-Identifier: AGPL-3.0-only
//! The tenant's local administrators, who may use a password while nobody else may: adding one,
//! taking one off, listing them. The user's row is locked first (`find_user`), so nothing changes
//! about them before the commit.

use erpcraft_audit::SignInChange;
use erpcraft_auth::LocalAdministrator;

use super::shared::{audit, begin_in, commit, ready_service};
use crate::cli::UserRef;
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::begin_as_owner;
use crate::user::{Switched, find_user, parse_email};

/// Makes the user `named` names a local administrator.
///
/// # Errors
/// [`AdminError::Auth`], [`AdminError::UnknownTenant`], [`AdminError::UnknownUser`],
/// [`AdminError::Audit`], what the set-up check refuses, or [`AdminError::Database`].
pub async fn add_local_admin(admin: &Admin, named: &UserRef) -> Result<Switched, AdminError> {
    set_listed(admin, named, true).await
}

/// Takes the user `named` names off the list.
///
/// # Errors
/// As [`add_local_admin`]; [`AdminError::Auth`] also when password sign-in is off and no other
/// local administrator could take their place.
pub async fn remove_local_admin(admin: &Admin, named: &UserRef) -> Result<Switched, AdminError> {
    set_listed(admin, named, false).await
}

/// The local administrators of the tenant named `tenant`, by email.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`], what the set-up check refuses, or
/// [`AdminError::Database`].
pub async fn list_local_admins(
    admin: &Admin,
    tenant: &str,
) -> Result<Vec<LocalAdministrator>, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant).await?;
    let listed =
        auth.list_local_administrators_on(&mut tx, tenant).await.map_err(AdminError::Auth)?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    Ok(listed)
}

/// The one transaction that puts the user on the list or takes them off, with its event.
async fn set_listed(
    admin: &Admin,
    named: &UserRef,
    is_listed: bool,
) -> Result<Switched, AdminError> {
    let email = parse_email(&named.email)?;
    let auth = ready_service(admin).await?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let found = find_user(&mut tx, (named, &email)).await?;
    let target = (found.tenant, found.user);
    let (changed, change) = if is_listed {
        let added = auth.add_local_administrator_on(&mut tx, target).await;
        (added, SignInChange::LocalAdminAdded(found.user))
    } else {
        let removed = auth.remove_local_administrator_on(&mut tx, target).await;
        (removed, SignInChange::LocalAdminRemoved(found.user))
    };
    let changed = changed.map_err(AdminError::Auth)?;
    if changed {
        audit(&mut tx, admin, (found.tenant, change)).await?;
    }
    commit(tx).await?;
    Ok(Switched { user: found.account(&email), changed })
}
