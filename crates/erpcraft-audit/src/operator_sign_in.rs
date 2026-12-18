// SPDX-License-Identifier: AGPL-3.0-only
//! [`record_sign_in_change_by_operator`]: one row in `security_events` for a change an
//! [`Operator`] made to how a tenant's users sign in (#102): its provider, whether passwords may
//! be used, its local administrators, the opening or removal of a user's link, and whom it
//! requires two-factor sign-in of (#23).
//!
//! Only the tables' owner may make such a change, so only an operator's row can say it was made
//! (`erpcraft-db`'s `migrations/20261225090000_sign_in_providers.sql`). The one event of this kind
//! that is nobody's here is `provider_link_made`: the user's own sign-in makes the link, and
//! erpcraft-auth writes the row in that transaction.

use erpcraft_auth::{TenantId, TwoFactorRule, UserId};
use sqlx::PgConnection;

use crate::error::AuditLogError;
use crate::operator::Operator;

const INSERT: &str = "INSERT INTO security_events \
     (tenant_id, event, user_id, system_actor, os_user, provider_issuer) \
     VALUES ($1, $2, $3, $4, $5, $6)";

/// A change to how a tenant's users sign in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInChange<'change> {
    /// The tenant got a provider.
    ProviderSet {
        /// Its issuer.
        issuer: &'change str,
    },
    /// The tenant's provider, or one of its settings, is another.
    ProviderChanged {
        /// The issuer now.
        issuer: &'change str,
    },
    /// The tenant's provider was removed.
    ProviderRemoved {
        /// The issuer it had.
        issuer: &'change str,
    },
    /// Only the local administrators may use a password now.
    PasswordSignInOff,
    /// Everybody may use a password again.
    PasswordSignInOn,
    /// A user became a local administrator.
    LocalAdminAdded(UserId),
    /// A user is no longer a local administrator.
    LocalAdminRemoved(UserId),
    /// Linking was opened for a user.
    LinkOpened(UserId),
    /// A user's link, or their open window, was removed.
    LinkRemoved(UserId),
    /// The tenant requires two-factor sign-in of these people now.
    TwoFactorRequired(TwoFactorRule),
}

impl<'change> SignInChange<'change> {
    /// The `event` column's value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProviderSet { .. } => "provider_set",
            Self::ProviderChanged { .. } => "provider_changed",
            Self::ProviderRemoved { .. } => "provider_removed",
            Self::PasswordSignInOff => "password_sign_in_off",
            Self::PasswordSignInOn => "password_sign_in_on",
            Self::LocalAdminAdded(_) => "local_admin_added",
            Self::LocalAdminRemoved(_) => "local_admin_removed",
            Self::LinkOpened(_) => "provider_link_opened",
            Self::LinkRemoved(_) => "provider_link_removed",
            Self::TwoFactorRequired(TwoFactorRule::Nobody) => "two_factor_required_nobody",
            Self::TwoFactorRequired(TwoFactorRule::Administrators) => "two_factor_required_admins",
            Self::TwoFactorRequired(TwoFactorRule::Everyone) => "two_factor_required_everyone",
        }
    }

    /// The user it is about; none for a change to the whole tenant.
    const fn user(self) -> Option<UserId> {
        match self {
            Self::LocalAdminAdded(user)
            | Self::LocalAdminRemoved(user)
            | Self::LinkOpened(user)
            | Self::LinkRemoved(user) => Some(user),
            _ => None,
        }
    }

    /// The issuer it is about, for a change to the provider.
    const fn issuer(self) -> Option<&'change str> {
        match self {
            Self::ProviderSet { issuer }
            | Self::ProviderChanged { issuer }
            | Self::ProviderRemoved { issuer } => Some(issuer),
            _ => None,
        }
    }
}

/// Writes the security event of `operator` making `change` in `tenant`, on `conn`. Call it inside
/// the transaction that makes the change, after the change, so the row commits or rolls back with
/// it.
///
/// # Errors
/// [`AuditLogError::Database`] (the caller's transaction is then aborted, and must roll back).
pub async fn record_sign_in_change_by_operator(
    conn: &mut PgConnection,
    (tenant, change): (TenantId, SignInChange<'_>),
    operator: &Operator,
) -> Result<(), AuditLogError> {
    sqlx::query(INSERT)
        .bind(tenant.0)
        .bind(change.as_str())
        .bind(change.user().map(|user| user.0))
        .bind(operator.program())
        .bind(operator.os_user())
        .bind(change.issuer())
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_names_a_user_or_an_issuer_or_neither() {
        let issuer = "https://id.example";
        let set = SignInChange::ProviderSet { issuer };
        assert_eq!((set.as_str(), set.user(), set.issuer()), ("provider_set", None, Some(issuer)));
        let added = SignInChange::LocalAdminAdded(UserId(7));
        assert_eq!((added.user(), added.issuer()), (Some(UserId(7)), None));
        let off = SignInChange::PasswordSignInOff;
        assert_eq!((off.user(), off.issuer()), (None, None));
    }

    #[test]
    fn each_two_factor_rule_has_its_event_about_the_whole_tenant() {
        let events: Vec<&str> = TwoFactorRule::ALL
            .into_iter()
            .map(|rule| SignInChange::TwoFactorRequired(rule).as_str())
            .collect();
        let expected = [
            "two_factor_required_nobody",
            "two_factor_required_admins",
            "two_factor_required_everyone",
        ];
        assert_eq!(events, expected);
        let everyone = SignInChange::TwoFactorRequired(TwoFactorRule::Everyone);
        assert_eq!((everyone.user(), everyone.issuer()), (None, None));
    }
}
