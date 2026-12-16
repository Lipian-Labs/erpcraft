// SPDX-License-Identifier: AGPL-3.0-only
//! [`AuthService::check_current_password`]: the current password given by users changing their
//! own, checked with a sign-in's guarantees, and [`AuthService::ensure_password_unchanged_on`],
//! which ties the change's write to that check.
//!
//! The check is its own short transaction, shaped as a sign-in (`flow.rs`) and taking its locks
//! in the same order, so the two are counted in one order and can't wait on each other:
//!
//! 1. the advisory lock a sign-in with the account's email takes (`attempts::lock`);
//! 2. the time, read once the lock is held, and the limits a sign-in obeys (`limit_refusal`): an
//!    address over its rate limit or an account locked by failures is refused with the same
//!    error as a sign-in from there (pending, as in 5; recorded, it is `refused`, as a sign-in
//!    is);
//! 3. the user's stored hash and argon2's verdict on the password (on tokio's blocking threads;
//!    against the dummy hash when the user has none, so the answer takes as long; nothing when
//!    it is longer than sign-in will hash);
//! 4. a right password: the commit, and a [`VerifiedPassword`];
//! 5. a wrong password, or a right one in a tenant that takes only its local administrators'
//!    passwords when the user is not one, like a limit in 2: a [`PendingRefusal`] (`pending.rs`),
//!    the transaction and its lock still open, which the caller must decide on: record it (a
//!    refused password as a `failed` attempt with that time, as at the sign-in form, so guessing
//!    here counts towards the same lockout and address limit; a limit as `refused`) and commit, or
//!    withdraw it (roll back, nothing recorded) when it has a reason the refusal was no guess,
//!    such as a duplicate of a change that committed meanwhile. It lends its connection for the
//!    caller's look before it decides. Dropped undecided, it rolls back and records nothing.
//!
//! The transaction is `READ COMMITTED`, set as its first statement, so the caller's look on the
//! pending refusal's connection sees what committed after the hash was read. Sign-in itself
//! records its refusals as before.
//!
//! A right password records nothing, so a password change never clears the account's failures
//! (only a successful sign-in does), and returns a [`VerifiedPassword`]: the hash the password
//! was verified against. The caller's write transaction then runs
//! [`AuthService::ensure_password_unchanged_on`] before it sets the new password: it locks the
//! user's row (the sign-in re-check's no-op `UPDATE`, `recheck.rs`) and refuses unless the stored
//! hash is still, byte for byte, the one verified, without hashing again. A reset that committed
//! after the check is caught there; one that comes later waits for the write's row lock.

use std::net::IpAddr;

use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::{AuthError, CredentialRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::password::{Password, StoredHash, verify_password};
use crate::provider::may_use_password;
use crate::service::{AuthService, run_blocking};
use crate::sign_in::attempts::{Attempt, limit_refusal, lock};
use crate::sign_in::pending::PendingRefusal;
use crate::sign_in::recheck::recheck;

/// The email of user `$2` of tenant `$1`: the account's sign-in name, stored normalised.
const USER_EMAIL: &str = "SELECT email FROM \"user\" WHERE tenant_id = $1 AND id = $2";

/// User `$2` of tenant `$1`'s stored hash, or NULL.
const STORED_HASH: &str = "SELECT user_password_hash($1, $2)";

/// A current password to check: whose, as typed, and from where.
#[derive(Debug)]
pub struct CurrentPassword {
    /// The user changing their own password.
    pub principal: Principal,
    /// The current password as typed.
    pub password: Password,
    /// The client's address, for the per-address rate limit and the record.
    pub client_address: IpAddr,
}

/// Proof that a user's current password was checked: the user and the hash it was verified
/// against. Made only by [`AuthService::check_current_password`]; `Debug` prints nothing of the
/// hash.
#[derive(Debug, Clone)]
pub struct VerifiedPassword {
    principal: Principal,
    hash: StoredHash,
}

/// What a current password's check found.
#[derive(Debug)]
#[must_use = "a refusal must be recorded or withdrawn"]
pub enum PasswordCheck {
    /// The password is right: nothing was recorded, and the check's transaction has ended.
    Verified(VerifiedPassword),
    /// Refused: the password is wrong (or the user has none), the address is over its sign-in
    /// rate limit, or the account is locked. The caller must record or withdraw it.
    Refused(PendingRefusal),
}

impl VerifiedPassword {
    /// The user whose password was verified.
    pub fn principal(&self) -> Principal {
        self.principal
    }
}

impl AuthService {
    /// Checks `check`'s password against the user's stored one in a transaction of its own, as
    /// a sign-in checks one (see the module documentation): a right one ends the transaction
    /// and gives a proof; a wrong one (`WrongPassword`, or `NoPassword` for a user with no
    /// password), one the tenant no longer takes (`PasswordSignInOff`), or a limit reached (the
    /// address's rate limit, the account's lockout), gives a [`PendingRefusal`] the caller must
    /// record or withdraw.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if the tenant has no such user; [`AuthError::Database`],
    /// [`AuthError::Hashing`], [`AuthError::Task`]. Nothing is recorded with these.
    pub async fn check_current_password(
        &self,
        check: CurrentPassword,
    ) -> Result<PasswordCheck, AuthError> {
        let CurrentPassword { principal, password, client_address } = check;
        let (tenant, user) = (principal.tenant_id, principal.user_id);
        // Explicit, whatever the pool's default: the caller's look on a pending refusal's
        // connection must see what committed after the hash was read.
        let mut tx = self.begin_read_committed(tenant).await?;
        let email: Option<String> = sqlx::query_scalar(USER_EMAIL)
            .bind(tenant.0)
            .bind(user.0)
            .fetch_optional(&mut *tx)
            .await?;
        let email = email.ok_or(AuthError::NotFound)?;
        let mut attempt =
            Attempt { tenant, email: Some(email.as_str()), client_address, now: self.now() };
        lock(&mut tx, &attempt).await?;
        attempt.now = self.now();
        if let Some(limit) = limit_refusal(&mut tx, &attempt).await? {
            return Ok(PasswordCheck::Refused(PendingRefusal::limit(tx, &attempt, limit)));
        }
        match self.verify_allowed(&mut tx, principal, password).await? {
            Ok(hash) => {
                tx.commit().await?;
                Ok(PasswordCheck::Verified(VerifiedPassword { principal, hash }))
            }
            Err(refusal) => {
                Ok(PasswordCheck::Refused(PendingRefusal::credentials(tx, &attempt, refusal)))
            }
        }
    }

    /// Inside the caller's transaction, before it sets user `user` of `tenant`'s new password:
    /// locks the user's row and refuses unless `proof` is of that user and the stored hash is
    /// still the one `proof`'s password was verified against (and the user still enabled). The
    /// lock holds until the caller's transaction ends, so no reset can come between this and the
    /// write. Records no attempt: a hash replaced since the check is not a guess. The caller's
    /// transaction must have set the tenant (`crate::set_tenant`, #21).
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] (`WrongPassword` when another hash, or none, is stored
    /// now or `proof` is another user's; `UserDisabled`; `PasswordSignInOff`),
    /// [`AuthError::NotFound`] if the user is gone, [`AuthError::Database`].
    pub async fn ensure_password_unchanged_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
        proof: &VerifiedPassword,
    ) -> Result<(), AuthError> {
        let principal = Principal { tenant_id: tenant, user_id: user };
        if proof.principal != principal {
            return Err(AuthError::InvalidCredentials(CredentialRefusal::WrongPassword));
        }
        let conn: &mut PgConnection = tx;
        match recheck(conn, principal, &proof.hash).await? {
            Ok(()) => Ok(()),
            Err(CredentialRefusal::UnknownEmail) => Err(AuthError::NotFound),
            Err(refusal) => Err(AuthError::InvalidCredentials(refusal)),
        }
    }

    /// As [`AuthService::verify_stored`], and refused when the tenant takes only its local
    /// administrators' passwords and the user is not one.
    async fn verify_allowed(
        &self,
        conn: &mut PgConnection,
        principal: Principal,
        password: Password,
    ) -> Result<Result<StoredHash, CredentialRefusal>, AuthError> {
        let whose = (principal.tenant_id, principal.user_id);
        let verified = self.verify_stored(&mut *conn, whose, password).await?;
        if verified.is_ok() && !may_use_password(conn, principal).await? {
            return Ok(Err(CredentialRefusal::PasswordSignInOff));
        }
        Ok(verified)
    }

    /// The user's stored hash if `password` matches it, or why not.
    async fn verify_stored(
        &self,
        conn: &mut PgConnection,
        (tenant, user): (TenantId, UserId),
        password: Password,
    ) -> Result<Result<StoredHash, CredentialRefusal>, AuthError> {
        let stored: Option<String> =
            sqlx::query_scalar(STORED_HASH).bind(tenant.0).bind(user.0).fetch_one(conn).await?;
        let stored = stored.map(StoredHash::from_phc);
        let against = stored.clone().unwrap_or_else(|| self.dummy_hash().clone());
        let matches = if password.exceeds_sign_in_cap() {
            false
        } else {
            run_blocking(move || verify_password(&password, &against)).await?
        };
        Ok(match (stored, matches) {
            (None, _) => Err(CredentialRefusal::NoPassword),
            (Some(_), false) => Err(CredentialRefusal::WrongPassword),
            (Some(hash), true) => Ok(hash),
        })
    }
}
