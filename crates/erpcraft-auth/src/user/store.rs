// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/user/user.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Creating users, setting their passwords and disabling them.
//!
//! - Disabling a user revokes every session they have, as Frappe's `check_enable_disable`
//!   clears a disabled user's sessions. Their API keys are refused while they are disabled and
//!   work again if they are enabled again; their sessions do not come back.
//! - Setting a password signs the user out everywhere, as Frappe does with
//!   `logout_all_sessions` (on by default for a password change).
//! - The password hash is written through `user_set_password_hash`, a function the migration
//!   defines: the application role may not write `user_passwords` directly.

use crate::error::AuthError;
use crate::ids::{TenantId, UserId};
use crate::password::{Password, hash_password};
use crate::service::{AuthService, is_foreign_key_violation, is_unique_violation, run_blocking};
use crate::session::revoke_user_sessions;
use crate::user::NewUser;

impl AuthService {
    /// Creates a user of `tenant`, enabled and with no password (so nobody can sign in as them
    /// until one is set), and returns their id.
    ///
    /// # Errors
    /// [`AuthError::InvalidUser`] naming a refused field, [`AuthError::EmailTaken`] if another
    /// user of the tenant has the email, or [`AuthError::Database`].
    pub async fn create_user(
        &self,
        tenant: TenantId,
        new_user: &NewUser<'_>,
    ) -> Result<UserId, AuthError> {
        let user = new_user.check().map_err(AuthError::InvalidUser)?;
        let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO \"user\" \
               (tenant_id, name, email, full_name, language, time_zone, user_type) \
             VALUES ($1, $2, $2, $3, $4, $5, $6) \
             RETURNING id",
        )
        .bind(tenant.0)
        .bind(user.email.as_str())
        .bind(user.full_name.as_str())
        .bind(user.language.as_deref())
        .bind(user.time_zone.as_deref())
        .bind(user.user_type.as_str())
        .fetch_one(self.pool())
        .await;
        match inserted {
            Ok(id) => Ok(UserId(id)),
            Err(error) if is_unique_violation(&error) => Err(AuthError::EmailTaken),
            Err(error) => Err(AuthError::Database(error)),
        }
    }

    /// Sets `user`'s password, if it meets the policy, and revokes all their sessions.
    ///
    /// # Errors
    /// [`AuthError::WeakPassword`], [`AuthError::NotFound`] if `tenant` has no such user, or
    /// [`AuthError::Database`], [`AuthError::Hashing`], [`AuthError::Random`].
    pub async fn set_password(
        &self,
        tenant: TenantId,
        user: UserId,
        password: Password,
    ) -> Result<(), AuthError> {
        password.check_policy().map_err(AuthError::WeakPassword)?;
        let stored = run_blocking(move || hash_password(&password)).await?;
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let written = sqlx::query(
            "SELECT user_set_password_hash($1, $2, $3, \
                 'epoch'::timestamptz + $4::bigint * interval '1 microsecond')",
        )
        .bind(tenant.0)
        .bind(user.0)
        .bind(stored.as_phc())
        .bind(now.unix_micros())
        .execute(&mut *tx)
        .await;
        match written {
            Ok(_) => {}
            Err(error) if is_foreign_key_violation(&error) => return Err(AuthError::NotFound),
            Err(error) => return Err(AuthError::Database(error)),
        }
        revoke_user_sessions(&mut tx, (tenant, user), now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Disables `user`: they can no longer sign in, every session they have is revoked, and
    /// their API keys are refused while they stay disabled.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, or [`AuthError::Database`].
    pub async fn disable_user(&self, tenant: TenantId, user: UserId) -> Result<(), AuthError> {
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let updated = sqlx::query(
            "UPDATE \"user\" \
                SET enabled = false, \
                    modified_at = 'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant.0)
        .bind(user.0)
        .bind(now.unix_micros())
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Err(AuthError::NotFound);
        }
        revoke_user_sessions(&mut tx, (tenant, user), now).await?;
        tx.commit().await?;
        Ok(())
    }
}
