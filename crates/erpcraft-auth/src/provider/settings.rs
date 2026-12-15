// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's provider and its password rule: reading them, and changing them as the tables'
//! owner.
//!
//! - The writes take the caller's transaction, so the caller's security event commits with them,
//!   and work only on a connection acting as the tables' owner (`erpcraft-admin`'s).
//! - Another issuer, or another claim, names other accounts: the links made for the old one, the
//!   open windows and the sessions started through it go. Another client id, secret name or label
//!   leaves them, since the accounts are the same.
//! - Passwords can be turned off only while the tenant keeps a local administrator who could use
//!   one; Postgres decides that (`keep_local_administrator`), under a lock on the provider's row.

use sqlx::{PgConnection, Postgres, Transaction};

use super::new_provider::NewSignInProvider;
use super::types::{SignInProviderSettings, SubjectClaim};
use crate::error::AuthError;
use crate::ids::{TenantId, UserId};
use crate::service::{AuthService, guarded_write, is_refused_by};
use crate::session::{revoke_password_sessions, revoke_provider_sessions};

/// The constraint that keeps a provider while passwords are off.
const KEEP_PROVIDER: &str = "sign_in_providers_keep";

const READ: &str = "SELECT issuer::text, client_id::text, secret_name::text, label::text, \
            subject_claim::text, password_sign_in \
       FROM sign_in_providers WHERE tenant_id = $1";

/// As [`READ`], the row locked against every sign-in and every other change.
const READ_FOR_UPDATE: &str = "SELECT issuer::text, client_id::text, secret_name::text, \
            label::text, subject_claim::text, password_sign_in \
       FROM sign_in_providers WHERE tenant_id = $1 FOR UPDATE";

const INSERT: &str = "INSERT INTO sign_in_providers \
       (tenant_id, issuer, client_id, secret_name, label, subject_claim) \
     VALUES ($1, $2, $3, $4, $5, $6)";

const UPDATE: &str = "UPDATE sign_in_providers \
        SET issuer = $2, client_id = $3, secret_name = $4, label = $5, subject_claim = $6 \
      WHERE tenant_id = $1";

const DELETE: &str = "DELETE FROM sign_in_providers WHERE tenant_id = $1 RETURNING issuer::text";

/// Sets the password rule, only if it is another one.
const SET_PASSWORD_SIGN_IN: &str = "UPDATE sign_in_providers SET password_sign_in = $2 \
      WHERE tenant_id = $1 AND password_sign_in <> $2";

const DELETE_LINKS: &str = "DELETE FROM provider_links WHERE tenant_id = $1 RETURNING user_id";

/// What a sign-in under way with the old provider left, and the windows opened for it.
const DELETE_UNDER_WAY: [&str; 3] = [
    "DELETE FROM provider_link_windows WHERE tenant_id = $1",
    "DELETE FROM provider_sign_ins WHERE tenant_id = $1",
    "DELETE FROM provider_sign_in_codes WHERE tenant_id = $1",
];

/// A row of [`READ`].
type SettingsRow = (String, String, String, String, String, bool);

/// What setting a provider did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderChange {
    /// The tenant had none.
    Set,
    /// The tenant had another, or the same with other settings.
    Changed,
    /// It was already so: nothing was written.
    Unchanged,
}

/// A provider set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSet {
    /// The settings now.
    pub settings: SignInProviderSettings,
    /// What changed.
    pub change: ProviderChange,
    /// The users whose links went, because the issuer or the claim is another.
    pub unlinked: Vec<UserId>,
}

/// A provider removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRemoved {
    /// Its issuer.
    pub issuer: String,
    /// The users whose links went with it.
    pub unlinked: Vec<UserId>,
}

impl AuthService {
    /// The provider `tenant` signs in through, or `None` when it has none.
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn sign_in_provider(
        &self,
        tenant: TenantId,
    ) -> Result<Option<SignInProviderSettings>, AuthError> {
        let mut conn = self.pool().acquire().await?;
        self.sign_in_provider_on(&mut conn, tenant).await
    }

    /// As [`AuthService::sign_in_provider`], on the caller's connection.
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn sign_in_provider_on(
        &self,
        conn: &mut PgConnection,
        tenant: TenantId,
    ) -> Result<Option<SignInProviderSettings>, AuthError> {
        let row: Option<SettingsRow> =
            sqlx::query_as(READ).bind(tenant.0).fetch_optional(conn).await?;
        Ok(row.map(settings_of))
    }

    /// Sets `tenant`'s provider, as the tables' owner, inside the caller's transaction. The
    /// password rule stays as it is (everybody may, for a tenant that had no provider). With
    /// another issuer or claim, the links, windows and provider sessions of the old one go.
    ///
    /// # Errors
    /// [`AuthError::InvalidProvider`] naming the setting refused, or [`AuthError::Database`]. The
    /// caller's transaction must then roll back.
    pub async fn set_sign_in_provider_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, new): (TenantId, &NewSignInProvider<'_>),
    ) -> Result<ProviderSet, AuthError> {
        let conn: &mut PgConnection = tx;
        let row: Option<SettingsRow> =
            sqlx::query_as(READ_FOR_UPDATE).bind(tenant.0).fetch_optional(&mut *conn).await?;
        let Some(old) = row.map(settings_of) else {
            let settings = new.check(None).map_err(AuthError::InvalidProvider)?;
            write_settings(conn, INSERT, (tenant, &settings)).await?;
            let change = ProviderChange::Set;
            return Ok(ProviderSet { settings, change, unlinked: Vec::new() });
        };
        let settings = new.check(Some(&old)).map_err(AuthError::InvalidProvider)?;
        if settings == old {
            let change = ProviderChange::Unchanged;
            return Ok(ProviderSet { settings, change, unlinked: Vec::new() });
        }
        write_settings(&mut *conn, UPDATE, (tenant, &settings)).await?;
        let names_same_accounts =
            settings.issuer == old.issuer && settings.subject_claim == old.subject_claim;
        let unlinked = if names_same_accounts {
            Vec::new()
        } else {
            self.forget_accounts(conn, tenant).await?
        };
        Ok(ProviderSet { settings, change: ProviderChange::Changed, unlinked })
    }

    /// Removes `tenant`'s provider with its links, windows and sessions, as the tables' owner,
    /// inside the caller's transaction.
    ///
    /// # Errors
    /// [`AuthError::NoSignInProvider`], [`AuthError::PasswordSignInOff`] while passwords are off
    /// (nobody but the local administrators could sign in), or [`AuthError::Database`]. The
    /// caller's transaction must then roll back.
    pub async fn remove_sign_in_provider_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        tenant: TenantId,
    ) -> Result<ProviderRemoved, AuthError> {
        let conn: &mut PgConnection = tx;
        let deleted: Result<Option<String>, sqlx::Error> =
            sqlx::query_scalar(DELETE).bind(tenant.0).fetch_optional(&mut *conn).await;
        let issuer = match deleted {
            Ok(issuer) => issuer.ok_or(AuthError::NoSignInProvider)?,
            Err(error) if is_refused_by(&error, KEEP_PROVIDER) => {
                return Err(AuthError::PasswordSignInOff);
            }
            Err(error) => return Err(AuthError::Database(error)),
        };
        let unlinked = self.forget_accounts(conn, tenant).await?;
        Ok(ProviderRemoved { issuer, unlinked })
    }

    /// Lets everybody in `tenant` sign in with a password, or only its local administrators, as
    /// the tables' owner, inside the caller's transaction. Turning it off revokes the password
    /// sessions of everybody else. `false` when it was already so, and nothing was written.
    ///
    /// # Errors
    /// [`AuthError::NoSignInProvider`], [`AuthError::LastLocalAdministrator`] when turning it off
    /// would leave nobody who could sign in with a password and manage the system, or
    /// [`AuthError::Database`]. The caller's transaction must then roll back.
    pub async fn set_password_sign_in_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, is_allowed): (TenantId, bool),
    ) -> Result<bool, AuthError> {
        let conn: &mut PgConnection = tx;
        let updated = sqlx::query(SET_PASSWORD_SIGN_IN)
            .bind(tenant.0)
            .bind(is_allowed)
            .execute(&mut *conn)
            .await
            .map_err(guarded_write)?;
        if updated.rows_affected() == 0 {
            let provider = self.sign_in_provider_on(conn, tenant).await?;
            return provider.map(|_| false).ok_or(AuthError::NoSignInProvider);
        }
        if !is_allowed {
            revoke_password_sessions(conn, tenant, self.now()).await?;
        }
        Ok(true)
    }

    /// Removes everything that named accounts at `tenant`'s old provider and revokes the sessions
    /// started through it; gives the users who were linked.
    async fn forget_accounts(
        &self,
        conn: &mut PgConnection,
        tenant: TenantId,
    ) -> Result<Vec<UserId>, AuthError> {
        let unlinked: Vec<i64> =
            sqlx::query_scalar(DELETE_LINKS).bind(tenant.0).fetch_all(&mut *conn).await?;
        for statement in DELETE_UNDER_WAY {
            sqlx::query(statement).bind(tenant.0).execute(&mut *conn).await?;
        }
        revoke_provider_sessions(conn, (tenant, None), self.now()).await?;
        Ok(unlinked.into_iter().map(UserId).collect())
    }
}

/// Runs `statement` ([`INSERT`] or [`UPDATE`]) with `settings`, but for the password rule.
async fn write_settings(
    conn: &mut PgConnection,
    statement: &'static str,
    (tenant, settings): (TenantId, &SignInProviderSettings),
) -> Result<(), AuthError> {
    sqlx::query(statement)
        .bind(tenant.0)
        .bind(&settings.issuer)
        .bind(&settings.client_id)
        .bind(&settings.secret_name)
        .bind(&settings.label)
        .bind(settings.subject_claim.as_str())
        .execute(conn)
        .await?;
    Ok(())
}

fn settings_of(
    (issuer, client_id, secret_name, label, claim, password_sign_in): SettingsRow,
) -> SignInProviderSettings {
    let subject_claim = SubjectClaim::from_column(&claim);
    SignInProviderSettings {
        issuer,
        client_id,
        secret_name,
        label,
        subject_claim,
        password_sign_in,
    }
}
