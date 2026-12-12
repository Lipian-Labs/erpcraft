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
//!    error as a sign-in from there, and recorded as `refused`, as a sign-in is;
//! 3. the user's stored hash and argon2's verdict on the password (on tokio's blocking threads;
//!    against the dummy hash when the user has none, so the answer takes as long; nothing when
//!    it is longer than sign-in will hash);
//! 4. a wrong password recorded as a `failed` attempt with that time, as a wrong password at the
//!    sign-in form is, so guessing here counts towards the same lockout and address limit;
//! 5. the commit, before the answer.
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
use crate::service::{AuthService, run_blocking};
use crate::sign_in::attempts::{Attempt, Outcome, limit_refusal, lock, record};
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

impl VerifiedPassword {
    /// The user whose password was verified.
    pub fn principal(&self) -> Principal {
        self.principal
    }
}

impl AuthService {
    /// Checks `check`'s password against the user's stored one in a transaction of its own,
    /// committed before it returns, as a sign-in checks one (see the module documentation).
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] (`WrongPassword`, or `NoPassword` for a user with no
    /// password), recorded as a failed attempt; [`AuthError::RateLimited`] or
    /// [`AuthError::AccountLocked`] when over a limit, recorded as refused;
    /// [`AuthError::NotFound`] if the tenant has no such user; [`AuthError::Database`],
    /// [`AuthError::Hashing`], [`AuthError::Task`].
    pub async fn check_current_password(
        &self,
        check: CurrentPassword,
    ) -> Result<VerifiedPassword, AuthError> {
        let CurrentPassword { principal, password, client_address } = check;
        let (tenant, user) = (principal.tenant_id, principal.user_id);
        let mut tx = self.pool().begin().await?;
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
        if let Some(refusal) = limit_refusal(&mut tx, &attempt).await? {
            record(&mut tx, &attempt, Outcome::Refused).await?;
            tx.commit().await?;
            return Err(refusal);
        }
        match self.verify_stored(&mut tx, (tenant, user), password).await? {
            Ok(hash) => {
                tx.commit().await?;
                Ok(VerifiedPassword { principal, hash })
            }
            Err(refusal) => {
                record(&mut tx, &attempt, Outcome::Failed).await?;
                tx.commit().await?;
                Err(AuthError::InvalidCredentials(refusal))
            }
        }
    }

    /// Inside the caller's transaction, before it sets user `user` of `tenant`'s new password:
    /// locks the user's row and refuses unless `proof` is of that user and the stored hash is
    /// still the one `proof`'s password was verified against (and the user still enabled). The
    /// lock holds until the caller's transaction ends, so no reset can come between this and the
    /// write. Records no attempt: a hash replaced since the check is not a guess.
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] (`WrongPassword` when another hash, or none, is stored
    /// now or `proof` is another user's; `UserDisabled`), [`AuthError::NotFound`] if the user is
    /// gone, [`AuthError::Database`].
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
