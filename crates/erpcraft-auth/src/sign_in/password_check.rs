// SPDX-License-Identifier: AGPL-3.0-only
//! [`AuthService::record_failed_password_check`]: a wrong current password, given by users
//! changing their own password, recorded as a failed sign-in attempt, so guessing it counts
//! towards the same lockout as guessing at the sign-in form.
//!
//! - **Its own transaction.** The caller's transaction (the password write) rolls back on the
//!   refusal, which would take a failure recorded in it along. So the failure is recorded on a
//!   pooled connection of its own and committed there, after the caller's transaction has ended:
//!   recording it while that transaction still held the user's row lock could wait on a sign-in
//!   that holds the email's lock and waits on the row (a wait across two connections Postgres
//!   cannot see as a deadlock).
//! - **The same lock as a sign-in.** The attempt takes the advisory lock a sign-in with the
//!   account's email takes (`attempts::lock`), so it is counted in order with sign-ins and none
//!   passes the lockout check meanwhile.
//! - **Failures only.** A successful password change records nothing, so it never clears the
//!   account's failures: only a successful sign-in does.
//! - The address is the client's, as the server's gates see it, and is counted towards the
//!   per-address limit as a failed sign-in from it is.

use std::net::IpAddr;

use crate::error::AuthError;
use crate::ids::{TenantId, UserId};
use crate::service::AuthService;
use crate::sign_in::attempts::{Attempt, Outcome, lock, record};

/// The email of user `$2` of tenant `$1`: the account's sign-in name, stored normalised.
const USER_EMAIL: &str = "SELECT email FROM \"user\" WHERE tenant_id = $1 AND id = $2";

impl AuthService {
    /// Records a wrong current password given by `user` of `tenant` from `client_address` as a
    /// failed sign-in attempt on their email, in a transaction of its own, committed before it
    /// returns. Call it after the transaction that refused the password has ended.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, or [`AuthError::Database`].
    pub async fn record_failed_password_check(
        &self,
        (tenant, user, client_address): (TenantId, UserId, IpAddr),
    ) -> Result<(), AuthError> {
        let mut tx = self.pool().begin().await?;
        let email: Option<String> = sqlx::query_scalar(USER_EMAIL)
            .bind(tenant.0)
            .bind(user.0)
            .fetch_optional(&mut *tx)
            .await?;
        let email = email.ok_or(AuthError::NotFound)?;
        let attempt =
            Attempt { tenant, email: Some(email.as_str()), client_address, now: self.now() };
        lock(&mut tx, &attempt).await?;
        record(&mut tx, &attempt, Outcome::Failed).await?;
        tx.commit().await?;
        Ok(())
    }
}
