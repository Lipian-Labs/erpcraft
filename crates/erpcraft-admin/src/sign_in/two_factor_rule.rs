// SPDX-License-Identifier: AGPL-3.0-only
//! `two-factor-sign-in require`: whom a tenant requires two-factor sign-in of, and the line that
//! shows it. A change is one transaction as `erpcraft_owner`: erpcraft-auth's method, then the
//! security event (`two_factor_required_nobody`, `_admins` or `_everyone`). What is already so is
//! left alone, and leaves no event. There is no route for it in the server.

use erpcraft_audit::SignInChange;
use erpcraft_auth::TwoFactorRule;

use super::shared::{audit, begin_in, commit, ready_service};
use crate::error::AdminError;
use crate::operator::Admin;

/// Requires two-factor sign-in of `rule`'s people in the tenant named `tenant`. `false` when it
/// was so already, and nothing was written.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`], [`AdminError::Audit`], what the set-up
/// check refuses, or [`AdminError::Database`].
pub async fn set_two_factor_rule(
    admin: &Admin,
    (tenant, rule): (&str, TwoFactorRule),
) -> Result<bool, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant).await?;
    let is_changed =
        auth.set_two_factor_rule_on(&mut tx, (tenant, rule)).await.map_err(AdminError::Auth)?;
    if is_changed {
        audit(&mut tx, admin, (tenant, SignInChange::TwoFactorRequired(rule))).await?;
    }
    commit(tx).await?;
    Ok(is_changed)
}

/// Whom the tenant named `tenant` requires two-factor sign-in of.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`], what the set-up check refuses, or
/// [`AdminError::Database`].
pub async fn show_two_factor_rule(
    admin: &Admin,
    tenant: &str,
) -> Result<TwoFactorRule, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant).await?;
    let rule = auth.two_factor_rule_on(&mut tx, tenant).await.map_err(AdminError::Auth)?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    Ok(rule)
}

/// The line `two-factor-sign-in require` ends with.
pub(super) fn required_line(tenant: &str, (rule, is_changed): (TwoFactorRule, bool)) -> String {
    let now = match rule {
        TwoFactorRule::Nobody => format!("tenant {tenant} requires two-factor sign-in of nobody"),
        TwoFactorRule::Administrators => format!(
            "tenant {tenant} requires two-factor sign-in of its administrators (System Managers)"
        ),
        TwoFactorRule::Everyone => {
            format!("tenant {tenant} requires two-factor sign-in of everyone")
        }
    };
    if is_changed { now } else { format!("{now} already; nothing changed") }
}

/// The line `sign-in-provider show` ends with: the setting's name, a tab and the rule.
pub(super) fn rule_line(rule: TwoFactorRule) -> String {
    format!("two-factor-required\t{}", rule.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_set_or_left_alone_says_so() {
        assert_eq!(
            required_line("Acme", (TwoFactorRule::Everyone, true)),
            "tenant Acme requires two-factor sign-in of everyone"
        );
        assert_eq!(
            required_line("Acme", (TwoFactorRule::Administrators, true)),
            "tenant Acme requires two-factor sign-in of its administrators (System Managers)"
        );
        assert_eq!(
            required_line("Acme", (TwoFactorRule::Nobody, false)),
            "tenant Acme requires two-factor sign-in of nobody already; nothing changed"
        );
    }

    #[test]
    fn the_rule_is_shown_as_one_setting() {
        let shown: Vec<String> = TwoFactorRule::ALL.into_iter().map(rule_line).collect();
        assert_eq!(
            shown,
            [
                "two-factor-required\tnobody",
                "two-factor-required\tadministrators",
                "two-factor-required\teveryone"
            ]
        );
    }
}
