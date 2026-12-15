// SPDX-License-Identifier: AGPL-3.0-only
//! Setting, showing and removing a tenant's sign-in provider, and turning password sign-in off and
//! on. Each change is one transaction as `erpcraft_owner`: erpcraft-auth's method, then the
//! security event, and one `provider_link_removed` for each user whose link went with it. What is
//! already so is left alone, and leaves no event.

use erpcraft_audit::SignInChange;
use erpcraft_auth::{
    NewSignInProvider, ProviderChange, ProviderRemoved, ProviderSet, SignInProviderSettings,
    TenantId, UserId,
};
use sqlx::PgConnection;

use super::shared::{audit, begin_in, commit, ready_service};
use crate::cli::ProviderRequest;
use crate::error::AdminError;
use crate::operator::Admin;

/// Sets the provider `request` describes.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`] (a setting refused), [`AdminError::Audit`],
/// what the set-up check refuses, or [`AdminError::Database`]. Nothing is changed by any of them.
pub async fn set_provider(
    admin: &Admin,
    request: &ProviderRequest,
) -> Result<ProviderSet, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, &request.tenant).await?;
    let new = NewSignInProvider {
        issuer: &request.issuer,
        client_id: &request.client_id,
        secret_name: &request.secret_name,
        label: request.label.as_deref(),
    };
    let set =
        auth.set_sign_in_provider_on(&mut tx, (tenant, &new)).await.map_err(AdminError::Auth)?;
    audit_set(&mut tx, admin, (tenant, &set)).await?;
    commit(tx).await?;
    Ok(set)
}

/// The events of a provider or directory set: set or changed, unless it was so already, and one
/// for each user whose link went with the old one.
///
/// # Errors
/// [`AdminError::Audit`].
pub(super) async fn audit_set(
    conn: &mut PgConnection,
    admin: &Admin,
    (tenant, set): (TenantId, &ProviderSet),
) -> Result<(), AdminError> {
    let issuer = set.settings.issuer.as_str();
    let change = match set.change {
        ProviderChange::Set => Some(SignInChange::ProviderSet { issuer }),
        ProviderChange::Changed => Some(SignInChange::ProviderChanged { issuer }),
        ProviderChange::Unchanged => None,
    };
    if let Some(change) = change {
        audit(&mut *conn, admin, (tenant, change)).await?;
    }
    audit_unlinked(conn, admin, (tenant, &set.unlinked)).await
}

/// The provider of the tenant named `tenant`, if it has one: an OpenID Connect provider or a
/// directory.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`], what the set-up check refuses, or
/// [`AdminError::Database`].
pub async fn show_provider(
    admin: &Admin,
    tenant: &str,
) -> Result<Option<SignInProviderSettings>, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant).await?;
    let settings = auth.sign_in_provider_on(&mut tx, tenant).await.map_err(AdminError::Auth)?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    Ok(settings)
}

/// Removes the provider of the tenant named `tenant`, of either kind, with every link to it.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`] (no provider, or password sign-in is off),
/// [`AdminError::Audit`], what the set-up check refuses, or [`AdminError::Database`].
pub async fn remove_provider(admin: &Admin, tenant: &str) -> Result<ProviderRemoved, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant).await?;
    let removed =
        auth.remove_sign_in_provider_on(&mut tx, tenant).await.map_err(AdminError::Auth)?;
    let change = SignInChange::ProviderRemoved { issuer: &removed.issuer };
    audit(&mut tx, admin, (tenant, change)).await?;
    audit_unlinked(&mut tx, admin, (tenant, &removed.unlinked)).await?;
    commit(tx).await?;
    Ok(removed)
}

/// Lets everybody in the tenant named `tenant` use a password, or only its local administrators.
/// `false` when it was so already, and nothing was written.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`] (no provider, or no local administrator who
/// could sign in and manage the system), [`AdminError::Audit`], what the set-up check refuses, or
/// [`AdminError::Database`].
pub async fn set_password_sign_in(
    admin: &Admin,
    (tenant, is_allowed): (&str, bool),
) -> Result<bool, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant).await?;
    let is_changed = auth
        .set_password_sign_in_on(&mut tx, (tenant, is_allowed))
        .await
        .map_err(AdminError::Auth)?;
    if is_changed {
        let change = if is_allowed {
            SignInChange::PasswordSignInOn
        } else {
            SignInChange::PasswordSignInOff
        };
        audit(&mut tx, admin, (tenant, change)).await?;
    }
    commit(tx).await?;
    Ok(is_changed)
}

/// One event for each user whose link went with the provider.
async fn audit_unlinked(
    conn: &mut PgConnection,
    admin: &Admin,
    (tenant, unlinked): (TenantId, &[UserId]),
) -> Result<(), AdminError> {
    for user in unlinked {
        audit(&mut *conn, admin, (tenant, SignInChange::LinkRemoved(*user))).await?;
    }
    Ok(())
}
