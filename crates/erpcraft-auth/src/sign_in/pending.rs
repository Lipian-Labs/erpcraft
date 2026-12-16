// SPDX-License-Identifier: AGPL-3.0-only
//! [`PendingRefusal`]: a refusal of a current password's check whose attempt is not recorded
//! yet, still holding the check's transaction, and so the email's advisory lock, open until the
//! caller decides. Every refusal of the check comes this way: a wrong password (or none set), an
//! address over its sign-in rate limit, an account locked by failures.
//!
//! The caller may have a reason the refusal was not a guess: erpcraft-server's password route
//! looks at the request's idempotency key again, and a duplicate of a change that committed
//! while it was checked (its "current" password is the old one now, and a limit may have been
//! reached meanwhile) is answered with the stored response instead. So the check hands the
//! refusal back, and the caller must decide:
//!
//! - [`PendingRefusal::connection`] lends the transaction's connection for the caller's look
//!   before it decides (the transaction is `READ COMMITTED`, so each statement sees what has
//!   committed when it starts); whatever is written on it is recorded or rolled back with the
//!   refusal;
//! - [`PendingRefusal::record`] records the attempt as the check recorded it before it handed
//!   refusals back (`failed` for a wrong password, `refused` for a limit, with the time read
//!   under the lock), commits, and gives the error to answer with;
//! - [`PendingRefusal::withdraw`] rolls back: nothing is recorded.
//!
//! A refusal dropped without a decision rolls back too (sqlx rolls back a transaction dropped
//! open), so it records nothing; the type is `#[must_use]` so that is never by accident.

use std::net::IpAddr;

use sqlx::{PgConnection, Postgres, Transaction};

use crate::clock::Timestamp;
use crate::error::{AuthError, CredentialRefusal};
use crate::ids::TenantId;
use crate::sign_in::attempts::{Attempt, Outcome, record};

/// Why the check refused.
#[derive(Debug)]
enum Reason {
    /// A wrong password, or none set: recorded as `failed`.
    Credentials(CredentialRefusal),
    /// The address's rate limit or the account's lockout (the error a sign-in gets): recorded
    /// as `refused`.
    Limit(AuthError),
}

/// A refusal of the current password's check, its attempt not recorded yet; see the module
/// documentation. `Debug` shows the reason only.
#[must_use = "record the attempt or withdraw the refusal; dropped, it records nothing"]
pub struct PendingRefusal {
    /// The check's transaction, holding the email's advisory lock.
    tx: Transaction<'static, Postgres>,
    /// The attempt to record: tenant, normalised email, client address, time under the lock.
    attempt: (TenantId, String, IpAddr, Timestamp),
    reason: Reason,
}

impl std::fmt::Debug for PendingRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingRefusal").field("reason", &self.reason).finish_non_exhaustive()
    }
}

impl PendingRefusal {
    /// A wrong password's refusal holding `tx` open, for `attempt` once the caller decides.
    pub(crate) fn credentials(
        tx: Transaction<'static, Postgres>,
        attempt: &Attempt<'_>,
        refusal: CredentialRefusal,
    ) -> Self {
        Self::new(tx, attempt, Reason::Credentials(refusal))
    }

    /// A limit's refusal (`limit`, the error a sign-in gets) holding `tx` open, for `attempt`.
    pub(crate) fn limit(
        tx: Transaction<'static, Postgres>,
        attempt: &Attempt<'_>,
        limit: AuthError,
    ) -> Self {
        Self::new(tx, attempt, Reason::Limit(limit))
    }

    fn new(tx: Transaction<'static, Postgres>, attempt: &Attempt<'_>, reason: Reason) -> Self {
        let email = attempt.email.unwrap_or_default().to_owned();
        let attempt = (attempt.tenant, email, attempt.client_address, attempt.now);
        Self { tx, attempt, reason }
    }

    /// Why the password was refused, for the log, when it was a wrong password (or none set);
    /// `None` for a limit's refusal.
    pub fn credential_refusal(&self) -> Option<CredentialRefusal> {
        match self.reason {
            Reason::Credentials(refusal) => Some(refusal),
            Reason::Limit(_) => None,
        }
    }

    /// `true` for a refusal by the address's rate limit or the account's lockout.
    pub fn is_limit(&self) -> bool {
        matches!(self.reason, Reason::Limit(_))
    }

    /// The check's connection, inside its `READ COMMITTED` transaction and under the email's
    /// lock, for the caller's look before it decides; the transaction has set the user's tenant
    /// (#21). Whatever is written on it is recorded or rolled back with the refusal.
    pub fn connection(&mut self) -> &mut PgConnection {
        &mut self.tx
    }

    /// Records the attempt (`failed` for a wrong password, `refused` for a limit) and commits,
    /// releasing the email's lock. Gives the error to answer with: for a wrong password
    /// [`AuthError::InvalidCredentials`], as at sign-in; for a limit the error a sign-in gets
    /// ([`AuthError::RateLimited`] or [`AuthError::AccountLocked`], with its `retry_at`); or
    /// [`AuthError::Database`] if the record could not be written (then nothing is recorded).
    pub async fn record(self) -> AuthError {
        let Self { mut tx, attempt: (tenant, email, client_address, now), reason } = self;
        let attempt = Attempt { tenant, email: Some(email.as_str()), client_address, now };
        let (outcome, answer) = match reason {
            Reason::Credentials(refusal) => {
                (Outcome::Failed, AuthError::InvalidCredentials(refusal))
            }
            Reason::Limit(limit) => (Outcome::Refused, limit),
        };
        if let Err(error) = record(&mut tx, &attempt, outcome).await {
            return error;
        }
        match tx.commit().await {
            Ok(()) => answer,
            Err(error) => AuthError::Database(error),
        }
    }

    /// Withdraws the refusal: rolls back, records nothing, and releases the email's lock.
    ///
    /// # Errors
    /// [`AuthError::Database`] if the rollback fails (nothing is recorded either way).
    pub async fn withdraw(self) -> Result<(), AuthError> {
        self.tx.rollback().await?;
        Ok(())
    }
}
