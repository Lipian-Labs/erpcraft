// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's local administrators: the users who may sign in with a password while the tenant
//! has turned that off, so that a provider that fails locks nobody out for good. Written only as
//! the tables' owner, inside the caller's transaction, which must have set the tenant
//! (`crate::set_tenant`): removing one takes the provider's lock, which checks it (#21).

use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::AuthError;
use crate::ids::{TenantId, UserId};
use crate::service::{AuthService, guarded_write, is_foreign_key_violation};
use crate::session::revoke_password_sessions;

const INSERT: &str = "INSERT INTO local_administrators (tenant_id, user_id, added_at) \
     VALUES ($1, $2, 'epoch'::timestamptz + $3::bigint * interval '1 microsecond') \
     ON CONFLICT (tenant_id, user_id) DO NOTHING";

const DELETE: &str = "DELETE FROM local_administrators WHERE tenant_id = $1 AND user_id = $2";

/// Tenant `$1`'s local administrators by email, and what each has of what the last one must have.
const LIST: &str = "SELECT u.id, u.email::text, u.enabled, \
            EXISTS (SELECT FROM user_passwords AS p \
                     WHERE p.tenant_id = u.tenant_id AND p.user_id = u.id), \
            EXISTS (SELECT FROM user__roles AS ur \
                      JOIN \"role\" AS r ON r.tenant_id = ur.tenant_id AND r.id = ur.role \
                     WHERE ur.tenant_id = u.tenant_id AND ur.parent = u.id \
                       AND r.role_name = 'System Manager') \
       FROM local_administrators AS a \
       JOIN \"user\" AS u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
      WHERE a.tenant_id = $1 \
      ORDER BY u.email";

/// A local administrator, as a listing shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAdministrator {
    /// The user.
    pub user: UserId,
    /// Their email, as stored.
    pub email: String,
    /// Whether they are enabled.
    pub is_enabled: bool,
    /// Whether a password is set for them.
    pub has_password: bool,
    /// Whether they have the System Manager role.
    pub is_system_manager: bool,
}

impl LocalAdministrator {
    /// Whether they could sign in with a password and manage the system: passwords can be off
    /// only while a tenant has one such.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.is_enabled && self.has_password && self.is_system_manager
    }
}

impl AuthService {
    /// Puts `user` on `tenant`'s list. `false` when they were on it already.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, or [`AuthError::Database`]. The
    /// caller's transaction must then roll back.
    pub async fn add_local_administrator_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
    ) -> Result<bool, AuthError> {
        let conn: &mut PgConnection = tx;
        let inserted = sqlx::query(INSERT)
            .bind(tenant.0)
            .bind(user.0)
            .bind(self.now().unix_micros())
            .execute(conn)
            .await;
        match inserted {
            Ok(done) => Ok(done.rows_affected() > 0),
            Err(error) if is_foreign_key_violation(&error) => Err(AuthError::NotFound),
            Err(error) => Err(AuthError::Database(error)),
        }
    }

    /// Takes `user` off `tenant`'s list. While passwords are off, their password sessions are
    /// revoked: they may no longer sign in that way. `false` when they were not on it.
    ///
    /// # Errors
    /// [`AuthError::LastLocalAdministrator`] while passwords are off and no other local
    /// administrator could take their place, or [`AuthError::Database`]. The caller's transaction
    /// must then roll back.
    pub async fn remove_local_administrator_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
    ) -> Result<bool, AuthError> {
        let conn: &mut PgConnection = tx;
        let deleted = sqlx::query(DELETE)
            .bind(tenant.0)
            .bind(user.0)
            .execute(&mut *conn)
            .await
            .map_err(guarded_write)?;
        if deleted.rows_affected() == 0 {
            return Ok(false);
        }
        let provider = self.sign_in_provider_on(&mut *conn, tenant).await?;
        if provider.is_some_and(|provider| !provider.password_sign_in) {
            revoke_password_sessions(conn, tenant, self.now()).await?;
        }
        Ok(true)
    }

    /// `tenant`'s local administrators, by email, read on the caller's connection (the tables'
    /// owner's).
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn list_local_administrators_on(
        &self,
        conn: &mut PgConnection,
        tenant: TenantId,
    ) -> Result<Vec<LocalAdministrator>, AuthError> {
        let rows: Vec<(i64, String, bool, bool, bool)> =
            sqlx::query_as(LIST).bind(tenant.0).fetch_all(conn).await?;
        let listed =
            rows.into_iter().map(|(id, email, is_enabled, has_password, is_system_manager)| {
                LocalAdministrator {
                    user: UserId(id),
                    email,
                    is_enabled,
                    has_password,
                    is_system_manager,
                }
            });
        Ok(listed.collect())
    }
}
