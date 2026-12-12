// SPDX-License-Identifier: AGPL-3.0-only
//! [`PendingRefusal`]: a wrong current password whose failed attempt is not recorded yet, still
//! holding the check's transaction, and so the email's advisory lock, open until the caller
//! decides.
//!
//! The caller may have a reason the refusal was not a guess: erpcraft-server's password route
//! looks at the request's idempotency key again, and a duplicate of a change that committed
//! while it was checked (its "current" password is the old one now) is answered with the stored
//! response instead. So the check hands the refusal back, and the caller must decide:
//!
//! - [`PendingRefusal::record`] records the failed attempt with the time read under the lock,
//!   commits, and gives the error to answer with;
//! - [`PendingRefusal::withdraw`] rolls back: nothing is recorded.
//!
//! A refusal dropped without a decision rolls back too (sqlx rolls back a transaction dropped
//! open), so it records nothing; the type is `#[must_use]` so that is never by accident.

use std::net::IpAddr;

use sqlx::{Postgres, Transaction};

use crate::clock::Timestamp;
use crate::error::{AuthError, CredentialRefusal};
use crate::ids::TenantId;
use crate::sign_in::attempts::{Attempt, Outcome, record};

/// A wrong current password, its failed attempt not recorded yet; see the module documentation.
/// `Debug` shows the refusal only.
#[must_use = "record the failed attempt or withdraw the refusal; dropped, it records nothing"]
pub struct PendingRefusal {
    /// The check's transaction, holding the email's advisory lock.
    tx: Transaction<'static, Postgres>,
    /// The attempt to record: tenant, normalised email, client address, time under the lock.
    attempt: (TenantId, String, IpAddr, Timestamp),
    refusal: CredentialRefusal,
}

impl std::fmt::Debug for PendingRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingRefusal").field("refusal", &self.refusal).finish_non_exhaustive()
    }
}

impl PendingRefusal {
    /// A refusal holding `tx` open, for `attempt` once the caller decides.
    pub(crate) fn new(
        tx: Transaction<'static, Postgres>,
        attempt: &Attempt<'_>,
        refusal: CredentialRefusal,
    ) -> Self {
        let email = attempt.email.unwrap_or_default().to_owned();
        let attempt = (attempt.tenant, email, attempt.client_address, attempt.now);
        Self { tx, attempt, refusal }
    }

    /// Why the password was refused, for the log.
    pub fn refusal(&self) -> CredentialRefusal {
        self.refusal
    }

    /// Records the failed attempt and commits, releasing the email's lock. Gives the error to
    /// answer with: [`AuthError::InvalidCredentials`], as a wrong password at sign-in, or
    /// [`AuthError::Database`] if the record could not be written (then nothing is recorded).
    pub async fn record(self) -> AuthError {
        let Self { mut tx, attempt: (tenant, email, client_address, now), refusal } = self;
        let attempt = Attempt { tenant, email: Some(email.as_str()), client_address, now };
        if let Err(error) = record(&mut tx, &attempt, Outcome::Failed).await {
            return error;
        }
        match tx.commit().await {
            Ok(()) => AuthError::InvalidCredentials(refusal),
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
