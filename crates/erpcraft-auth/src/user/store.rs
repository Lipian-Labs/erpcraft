// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/user/user.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Creating users, setting their passwords, disabling them and enabling them again.
//!
//! - Disabling a user revokes every session they have, as Frappe's `check_enable_disable`
//!   clears a disabled user's sessions. Their API keys and agent keys are refused while they are
//!   disabled and work again if they are enabled again; their sessions do not come back.
//! - The last local administrator of a tenant whose password sign-in is off cannot be disabled:
//!   Postgres refuses it (`20261225090000_sign_in_providers.sql`), and it comes back as
//!   [`AuthError::LastLocalAdministrator`].
//! - Enabling a user changes only the flag: they sign in again with the password they had.
//! - Setting a password signs the user out everywhere, as Frappe does with
//!   `logout_all_sessions` (on by default for a password change).
//! - Setting a password and disabling a user lock the user's row (`FOR NO KEY UPDATE`, or the
//!   `UPDATE` itself) before anything else, so a sign-in that verified the old password cannot
//!   slip a session past them: a sign-in re-checks the user under a lock that conflicts with
//!   both (see `sign_in/recheck.rs`).
//! - The password hash is written through `user_set_password_hash`, a function the migration
//!   defines: the application role may not write `user_passwords` directly.
//! - Each write has a variant ending in `_on` that runs inside the caller's transaction
//!   (erpcraft-server's, which claims an idempotency key and writes the audit row in the same
//!   transaction); the plain methods run the same statements in a transaction of their own. The
//!   `_on` variants take a `Transaction`, not a bare connection, so they cannot run in
//!   autocommit, where the account write could commit and the session revocation after it fail
//!   (a new password in force with the old sessions alive), or the row lock end before the
//!   revocation. A password is checked and hashed first, by
//!   [`AuthService::prepare_password`], outside any transaction. The caller's transaction must
//!   have set the tenant (`crate::set_tenant`, #21): under row-level security nothing is seen
//!   otherwise, and `user_set_password_hash` refuses.
//! - A user changing their own password proves the current one first, in a transaction of its
//!   own shaped as a sign-in ([`AuthService::check_current_password`]), and the write is tied to
//!   that proof ([`AuthService::ensure_password_unchanged_on`]).

use sqlx::{PgConnection, Postgres, Transaction};

use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::{TenantId, UserId};
use crate::password::{Password, StoredHash, hash_password};
use crate::service::{
    AuthService, guarded_write, is_foreign_key_violation, is_unique_violation, run_blocking,
};
use crate::session::revoke_user_sessions;
use crate::user::NewUser;

/// A new password that met the policy, hashed and ready to store with
/// [`AuthService::set_password_on`]. Made by [`AuthService::prepare_password`] before the
/// caller's transaction begins, so a transaction that is run again does not hash again and holds
/// no locks while argon2 runs. Prints nothing of the hash in `Debug`.
#[derive(Debug, Clone)]
pub struct PreparedPassword(StoredHash);

impl PreparedPassword {
    /// The hash to store.
    pub(crate) fn stored(&self) -> &StoredHash {
        &self.0
    }
}

/// Locks user `$2` of tenant `$1`'s row against a sign-in's re-check (whose `UPDATE` takes the
/// same mode); a row means the user exists.
const LOCK_USER: &str = "SELECT 1 FROM \"user\" WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE";

/// Sets `enabled` of user `$2` of tenant `$1` to `$4` at time `$3`.
const SET_ENABLED: &str = "UPDATE \"user\" \
        SET enabled = $4, \
            modified_at = greatest( \
                'epoch'::timestamptz + $3::bigint * interval '1 microsecond', \
                modified_at + interval '1 microsecond') \
      WHERE tenant_id = $1 AND id = $2";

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
        let mut tx = self.begin(tenant).await?;
        let user = self.create_user_on(&mut tx, (tenant, new_user)).await?;
        tx.commit().await?;
        Ok(user)
    }

    /// As [`AuthService::create_user`], inside the caller's transaction: the caller commits or
    /// rolls back. After an error the caller's transaction is
    /// aborted and must roll back.
    ///
    /// # Errors
    /// As [`AuthService::create_user`].
    pub async fn create_user_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, new_user): (TenantId, &NewUser<'_>),
    ) -> Result<UserId, AuthError> {
        let conn: &mut PgConnection = tx;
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
        .fetch_one(conn)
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
        let prepared = self.prepare_password(password).await?;
        let mut tx = self.begin(tenant).await?;
        self.set_password_on(&mut tx, (tenant, user), &prepared).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Checks `password` against the policy and hashes it (on tokio's blocking threads), for
    /// [`AuthService::set_password_on`].
    ///
    /// # Errors
    /// [`AuthError::WeakPassword`], [`AuthError::Hashing`], [`AuthError::HashingParameters`],
    /// [`AuthError::Random`], [`AuthError::Task`].
    pub async fn prepare_password(
        &self,
        password: Password,
    ) -> Result<PreparedPassword, AuthError> {
        password.check_policy().map_err(AuthError::WeakPassword)?;
        let stored = run_blocking(move || hash_password(&password)).await?;
        Ok(PreparedPassword(stored))
    }

    /// Stores `password` as `user`'s and revokes all their sessions, inside the caller's
    /// transaction (so both commit or neither): the caller commits or rolls back. After an
    /// error the caller's transaction is aborted and must roll back. The user's row is locked
    /// first, so a sign-in in progress with the old password either finishes before (and its
    /// session is revoked here) or sees the new hash and is refused.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, or [`AuthError::Database`].
    pub async fn set_password_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
        password: &PreparedPassword,
    ) -> Result<(), AuthError> {
        let conn: &mut PgConnection = tx;
        let now = self.now();
        let found: Option<i32> = sqlx::query_scalar(LOCK_USER)
            .bind(tenant.0)
            .bind(user.0)
            .fetch_optional(&mut *conn)
            .await?;
        if found.is_none() {
            return Err(AuthError::NotFound);
        }
        let written = sqlx::query(
            "SELECT user_set_password_hash($1, $2, $3, \
                 'epoch'::timestamptz + $4::bigint * interval '1 microsecond')",
        )
        .bind(tenant.0)
        .bind(user.0)
        .bind(password.0.as_phc())
        .bind(now.unix_micros())
        .execute(&mut *conn)
        .await;
        match written {
            Ok(_) => {}
            Err(error) if is_foreign_key_violation(&error) => return Err(AuthError::NotFound),
            Err(error) => return Err(AuthError::Database(error)),
        }
        revoke_user_sessions(conn, (tenant, user), now).await
    }

    /// Disables `user`: they can no longer sign in, every session they have is revoked, and
    /// their API keys are refused while they stay disabled.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, [`AuthError::LastLocalAdministrator`]
    /// if the tenant's password sign-in is off and no other local administrator could take their
    /// place, or [`AuthError::Database`].
    pub async fn disable_user(&self, tenant: TenantId, user: UserId) -> Result<(), AuthError> {
        let mut tx = self.begin(tenant).await?;
        self.disable_user_on(&mut tx, (tenant, user)).await?;
        tx.commit().await?;
        Ok(())
    }

    /// As [`AuthService::disable_user`], inside the caller's transaction (so the disable and the
    /// revocation commit together or not at all): the caller commits or rolls back. Disabling a
    /// disabled user disables them again (their `modified_at` moves) and revokes any session left.
    /// `modified_at` becomes the service's time, or one microsecond past its old value if that
    /// is later (a clock behind the database's, a fake clock standing still), so the User
    /// record's version (erpcraft-records) strictly increases on every disable, as on every
    /// record update.
    ///
    /// # Errors
    /// As [`AuthService::disable_user`].
    pub async fn disable_user_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
    ) -> Result<(), AuthError> {
        let conn: &mut PgConnection = tx;
        let now = self.now();
        set_enabled(conn, (tenant, user), (false, now)).await?;
        revoke_user_sessions(conn, (tenant, user), now).await
    }

    /// Enables `user` again: they can sign in with the password they had, and their API keys
    /// work again. The sessions revoked when they were disabled do not come back.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, or [`AuthError::Database`].
    pub async fn enable_user(&self, tenant: TenantId, user: UserId) -> Result<(), AuthError> {
        let mut tx = self.begin(tenant).await?;
        self.enable_user_on(&mut tx, (tenant, user)).await?;
        tx.commit().await?;
        Ok(())
    }

    /// As [`AuthService::enable_user`], inside the caller's transaction: the caller commits or
    /// rolls back. Enabling an enabled user enables them again (their `modified_at` moves, as
    /// [`AuthService::disable_user_on`] moves it). The `UPDATE` locks the user's row as a
    /// disable's does, so an enable and a disable of one user run one after the other.
    ///
    /// # Errors
    /// As [`AuthService::enable_user`].
    pub async fn enable_user_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
    ) -> Result<(), AuthError> {
        let conn: &mut PgConnection = tx;
        set_enabled(conn, (tenant, user), (true, self.now())).await
    }
}

/// Sets whether `user` of `tenant` is enabled, at `now`: their row's `modified_at` becomes `now`,
/// or one microsecond past its old value if that is later.
///
/// # Errors
/// [`AuthError::NotFound`] if `tenant` has no such user, [`AuthError::LastLocalAdministrator`] if
/// Postgres keeps them enabled for that, or [`AuthError::Database`].
async fn set_enabled(
    conn: &mut PgConnection,
    (tenant, user): (TenantId, UserId),
    (enabled, now): (bool, Timestamp),
) -> Result<(), AuthError> {
    let updated = sqlx::query(SET_ENABLED)
        .bind(tenant.0)
        .bind(user.0)
        .bind(now.unix_micros())
        .bind(enabled)
        .execute(conn)
        .await
        .map_err(guarded_write)?;
    if updated.rows_affected() == 0 {
        return Err(AuthError::NotFound);
    }
    Ok(())
}
