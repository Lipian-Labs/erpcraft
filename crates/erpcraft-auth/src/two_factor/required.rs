// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's rule that requires two-factor sign-in (`tenants.require_two_factor`,
//! `migrations/20261229090000_require_two_factor.sql`): who it covers, and the operator's change.
//!
//! - [`TwoFactorRule`]: nobody (the default), the tenant's administrators (its users with the
//!   System Manager role), or everyone.
//! - **Who it covers:** a user the rule names who can be asked for a code at all, that is one
//!   who may sign in with their own ERPCraft password, or through the tenant's directory with an
//!   account linked to them. It is `proof.rs`'s rule for the password a set-up needs, read as one
//!   statement: someone it would ask nothing of ([`super::SetupProof::Nothing`]) signs in only
//!   through an OpenID Connect provider, where no code is ever asked for, and is not covered. API
//!   keys and agent keys are no sign-in, and nothing here looks at them.
//! - [`Coverage`] is read in one statement with no lock: for every request with an access token
//!   ([`crate::AuthService::authenticate_session`]) and for the status. Turning one's own factor
//!   off reads it again after `lock_provider` has share-locked the tenant's row, the row the
//!   operator's change updates, so the two wait for each other and cannot cross.
//! - The rule is changed only by the tables' owner (`erpcraft-admin`), inside its transaction.
//!   Nothing is revoked then: every request reads the rule as it is, so sessions older than the
//!   rule are held to it too.

use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::AuthError;
use crate::ids::{Principal, TenantId};
use crate::service::AuthService;

/// Whether the rule covers user `$2` of tenant `$1` (it names them, and they can be asked for a
/// code: see the module documentation), and whether their factor is on.
const COVERAGE: &str = "SELECT coalesce( \
            CASE t.require_two_factor \
                WHEN 'everyone' THEN true \
                WHEN 'administrators' THEN EXISTS ( \
                    SELECT FROM user__roles AS ur \
                      JOIN \"role\" AS r ON r.tenant_id = ur.tenant_id AND r.id = ur.role \
                     WHERE ur.tenant_id = t.id AND ur.parent = $2 \
                       AND r.role_name = 'System Manager') \
                ELSE false \
            END \
            AND ((EXISTS (SELECT FROM user_passwords AS pw \
                           WHERE pw.tenant_id = t.id AND pw.user_id = $2) \
                  AND (p.tenant_id IS NULL OR p.password_sign_in \
                       OR EXISTS (SELECT FROM local_administrators AS a \
                                   WHERE a.tenant_id = t.id AND a.user_id = $2))) \
                 OR (p.kind = 'ldap' \
                     AND EXISTS (SELECT FROM provider_links AS l \
                                  WHERE l.tenant_id = t.id AND l.user_id = $2))), \
            false), \
            EXISTS (SELECT FROM two_factor_secrets AS s \
                     WHERE s.tenant_id = t.id AND s.user_id = $2 AND s.confirmed_at IS NOT NULL) \
       FROM tenants AS t \
       LEFT JOIN sign_in_providers AS p ON p.tenant_id = t.id \
      WHERE t.id = $1";

/// Tenant `$1`'s rule.
const READ_RULE: &str = "SELECT require_two_factor::text FROM tenants WHERE id = $1";

/// Sets tenant `$1`'s rule to `$2`, unless it is so already.
const SET_RULE: &str = "UPDATE tenants SET require_two_factor = $2 \
      WHERE id = $1 AND require_two_factor <> $2";

/// Whom a tenant requires two-factor sign-in of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TwoFactorRule {
    /// Nobody: each person chooses. What every tenant starts with.
    #[default]
    Nobody,
    /// The tenant's users who hold the System Manager role.
    Administrators,
    /// Every user of the tenant.
    Everyone,
}

impl TwoFactorRule {
    /// Every rule, in the order the commands list them.
    pub const ALL: [Self; 3] = [Self::Nobody, Self::Administrators, Self::Everyone];

    /// The rule's name: the stored value, and the word the set-up program takes and shows.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Nobody => "nobody",
            Self::Administrators => "administrators",
            Self::Everyone => "everyone",
        }
    }

    /// The rule named `name` exactly, as [`TwoFactorRule::as_str`] writes it.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.as_str() == name)
    }
}

/// What the rule says of one user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Coverage {
    /// The rule covers them: their factor must be on, and stay on.
    pub(crate) is_required: bool,
    /// Their factor is on.
    pub(crate) is_on: bool,
}

impl Coverage {
    /// Whether they must turn the factor on before they may do anything else.
    pub(crate) const fn must_set_up(self) -> bool {
        self.is_required && !self.is_on
    }
}

/// What the rule of `principal`'s tenant says of them, on the caller's connection, which has set
/// the tenant. Takes no lock: a caller that must hold the rule still locks the tenant's row first.
///
/// # Errors
/// [`AuthError::Database`], also when the tenant's row is not visible (no tenant set).
pub(crate) async fn coverage(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Coverage, AuthError> {
    let (is_required, is_on): (bool, bool) = sqlx::query_as(COVERAGE)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_one(conn)
        .await?;
    Ok(Coverage { is_required, is_on })
}

impl AuthService {
    /// `tenant`'s rule, on the caller's connection, which has set the tenant.
    ///
    /// # Errors
    /// [`AuthError::Database`], also for a stored value this build does not know.
    pub async fn two_factor_rule_on(
        &self,
        conn: &mut PgConnection,
        tenant: TenantId,
    ) -> Result<TwoFactorRule, AuthError> {
        let name: String = sqlx::query_scalar(READ_RULE).bind(tenant.0).fetch_one(conn).await?;
        TwoFactorRule::from_name(&name).ok_or_else(|| {
            AuthError::Database(sqlx::Error::Protocol("an unknown two-factor rule".to_owned()))
        })
    }

    /// Sets `tenant`'s rule to `rule`, as the tables' owner, inside the caller's transaction, which
    /// has set the tenant. `false` when it was so already, and nothing was written. Waits for the
    /// sign-in steps under way that share-locked the tenant's row.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] when there is no such tenant, or [`AuthError::Database`]. The
    /// caller's transaction must then roll back.
    pub async fn set_two_factor_rule_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, rule): (TenantId, TwoFactorRule),
    ) -> Result<bool, AuthError> {
        let conn: &mut PgConnection = tx;
        let updated =
            sqlx::query(SET_RULE).bind(tenant.0).bind(rule.as_str()).execute(&mut *conn).await?;
        if updated.rows_affected() > 0 {
            return Ok(true);
        }
        match self.two_factor_rule_on(conn, tenant).await {
            Ok(_) => Ok(false),
            Err(AuthError::Database(sqlx::Error::RowNotFound)) => Err(AuthError::NotFound),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_rule_reads_back_from_its_name_and_nothing_else_does() {
        for rule in TwoFactorRule::ALL {
            assert_eq!(TwoFactorRule::from_name(rule.as_str()), Some(rule));
        }
        let names: Vec<&str> = TwoFactorRule::ALL.iter().map(|rule| rule.as_str()).collect();
        assert_eq!(names, ["nobody", "administrators", "everyone"]);
        for typed in ["", "Everyone", " everyone", "admins", "all", "none"] {
            assert_eq!(TwoFactorRule::from_name(typed), None, "{typed:?}");
        }
        assert_eq!(TwoFactorRule::default(), TwoFactorRule::Nobody);
    }

    #[test]
    fn only_a_covered_user_whose_factor_is_off_must_set_it_up() {
        let cases =
            [(false, false, false), (false, true, false), (true, true, false), (true, false, true)];
        for (is_required, is_on, must) in cases {
            assert_eq!(
                Coverage { is_required, is_on }.must_set_up(),
                must,
                "{is_required} {is_on}"
            );
        }
    }
}
