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
//!   [`AuthService::prepare_password`], outside any transaction.
//! - A user changing their own password proves the current one first
//!   ([`AuthService::verify_current_password_on`]), checked as sign-in checks a password.

use std::sync::Arc;

use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::{AuthError, CredentialRefusal};
use crate::ids::{TenantId, UserId};
use crate::password::{Password, StoredHash, hash_password, verify_password};
use crate::service::{AuthService, is_foreign_key_violation, is_unique_violation, run_blocking};
use crate::session::revoke_user_sessions;
use crate::sign_in::account_lock;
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
/// Locks a user's row as [`LOCK_USER`] does and reads their email.
const LOCK_USER_EMAIL: &str =
    "SELECT email FROM \"user\" WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE";
const LOCK_USER: &str = "SELECT 1 FROM \"user\" WHERE tenant_id = $1 AND id = $2 FOR NO KEY UPDATE";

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
        let mut tx = self.pool().begin().await?;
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
        let mut tx = self.pool().begin().await?;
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

    /// Checks that `password` is `user`'s current password, inside the caller's transaction
    /// (the one that then sets the new password): for a user changing their own password, so a
    /// stolen token alone can't take the account over. The password is verified against the
    /// stored argon2id hash on tokio's blocking threads, as at sign-in (the dummy hash when the
    /// user has none, so the answer takes as long; nothing when it is longer than sign-in will
    /// hash), and argon2 compares in constant time. A refusal is
    /// [`AuthError::InvalidCredentials`], as a wrong password at sign-in. It is not recorded in
    /// `sign_in_attempts` here, since the caller's transaction rolls back on it: the caller
    /// records it once that transaction has ended, with
    /// [`AuthService::record_failed_password_check`], so it counts towards the lockout.
    /// Shared (`Arc`) so a caller that runs its transaction again can verify again.
    ///
    /// The user's row is locked first (`FOR NO KEY UPDATE`, the mode `set_password_on` takes),
    /// and the hash read in a later statement, so at read committed the hash is the one left by
    /// any reset the lock waited for, and none can come between this check and a
    /// `set_password_on` that follows it in the same transaction (at repeatable read or
    /// serializable such a reset fails the transaction, which runs again). An account locked by
    /// failed sign-ins is refused with [`AuthError::AccountLocked`] before the password is
    /// looked at, as a sign-in is: a session's holder gets no way round the lock to test
    /// passwords.
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] (`WrongPassword`, or `NoPassword` for a user with no
    /// password), [`AuthError::AccountLocked`], [`AuthError::NotFound`] if `tenant` has no such
    /// user, [`AuthError::Database`], [`AuthError::Hashing`], [`AuthError::Task`].
    pub async fn verify_current_password_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
        password: Arc<Password>,
    ) -> Result<(), AuthError> {
        let conn: &mut PgConnection = tx;
        let stored = self.locked_hash(conn, (tenant, user)).await?;
        let has_password = stored.is_some();
        let hash = stored.map_or_else(|| self.dummy_hash().clone(), StoredHash::from_phc);
        let matches = if password.exceeds_sign_in_cap() {
            false
        } else {
            run_blocking(move || verify_password(&password, &hash)).await?
        };
        match (has_password, matches) {
            (false, _) => Err(AuthError::InvalidCredentials(CredentialRefusal::NoPassword)),
            (true, false) => Err(AuthError::InvalidCredentials(CredentialRefusal::WrongPassword)),
            (true, true) => Ok(()),
        }
    }

    /// Locks `user`'s row, refuses if the account is locked by failed sign-ins, then reads the
    /// stored password hash: three statements, so at read committed the hash is read after any
    /// wait for the lock and is the one a reset that came first left.
    async fn locked_hash(
        &self,
        conn: &mut PgConnection,
        (tenant, user): (TenantId, UserId),
    ) -> Result<Option<String>, AuthError> {
        let email: Option<String> = sqlx::query_scalar(LOCK_USER_EMAIL)
            .bind(tenant.0)
            .bind(user.0)
            .fetch_optional(&mut *conn)
            .await?;
        let email = email.ok_or(AuthError::NotFound)?;
        if let Some(locked) = account_lock(conn, (tenant, &email, self.now())).await? {
            return Err(locked);
        }
        let stored: Option<String> = sqlx::query_scalar("SELECT user_password_hash($1, $2)")
            .bind(tenant.0)
            .bind(user.0)
            .fetch_one(conn)
            .await?;
        Ok(stored)
    }

    /// Disables `user`: they can no longer sign in, every session they have is revoked, and
    /// their API keys are refused while they stay disabled.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, or [`AuthError::Database`].
    pub async fn disable_user(&self, tenant: TenantId, user: UserId) -> Result<(), AuthError> {
        let mut tx = self.pool().begin().await?;
        self.disable_user_on(&mut tx, (tenant, user)).await?;
        tx.commit().await?;
        Ok(())
    }

    /// As [`AuthService::disable_user`], inside the caller's transaction (so the disable and the
    /// revocation commit together or not at all): the caller commits or rolls back. Disabling a
    /// disabled user disables them again (their `modified_at` moves) and revokes any session left.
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
        let updated = sqlx::query(
            "UPDATE \"user\" \
                SET enabled = false, \
                    modified_at = 'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant.0)
        .bind(user.0)
        .bind(now.unix_micros())
        .execute(&mut *conn)
        .await?;
        if updated.rows_affected() == 0 {
            return Err(AuthError::NotFound);
        }
        revoke_user_sessions(conn, (tenant, user), now).await
    }
}
