// SPDX-License-Identifier: AGPL-3.0-only
//! The first step of a directory sign-in: the limits, then the row under way.
//!
//! One transaction, committed before the server asks the directory, so no transaction, lock or
//! pool connection is held while the network is. It takes the advisory lock a password sign-in
//! takes for the same key (`sign_in/attempts.rs`), checks the limits counting the rows under way
//! as failures, and writes this one. After the name's lock it takes the client address's, so guesses
//! at many names from one address cannot pass the address's limit together either (a password
//! sign-in does not take it: it would hold it while it hashes). A parallel guess waits for the lock
//! and then counts this row, so no more guesses can be asked of the directory at once than the
//! limit has room for.

use sqlx::PgConnection;

use super::name::limit_key;
use super::types::{BeginDirectorySignIn, DirectoryAttempt};
use crate::clock::Timestamp;
use crate::error::{AuthError, CredentialRefusal};
use crate::ids::TenantId;
use crate::provider::{ProviderKind, SignInProviderSettings, lock_provider};
use crate::service::AuthService;
use crate::sign_in::{
    Attempt, Outcome, limit_refusal, lock, lock_address, record, under_way_since,
};

/// Removes tenant `$1`'s rows under way that started at or before `$2`: never finished, so they
/// count no more.
const DELETE_STALE: &str = "DELETE FROM directory_sign_ins \
      WHERE tenant_id = $1 \
        AND started_at <= 'epoch'::timestamptz + $2::bigint * interval '1 microsecond'";

const INSERT_UNDER_WAY: &str = "INSERT INTO directory_sign_ins \
       (tenant_id, user_name, client_address, started_at) \
     VALUES ($1, $2, $3::inet, 'epoch'::timestamptz + $4::bigint * interval '1 microsecond') \
     RETURNING id";

impl AuthService {
    /// Begins a directory sign-in to `tenant`: the limits are checked as a password sign-in's are,
    /// for the name typed and the client's address, and the sign-in counts as a failure of both
    /// until [`AuthService::finish_directory_sign_in`] takes it, or for a minute. The server asks
    /// the directory in between, with the settings the attempt holds
    /// ([`DirectoryAttempt::settings`]).
    ///
    /// # Errors
    /// [`AuthError::NoSignInProvider`] when the tenant's provider is no directory (nothing is
    /// recorded), [`AuthError::RateLimited`] or [`AuthError::AccountLocked`] when over a limit
    /// (recorded as refused), [`AuthError::InvalidCredentials`] (`UnusableName`) for a name no
    /// directory could have (recorded as a failure of the address), or [`AuthError::Database`].
    pub async fn begin_directory_sign_in(
        &self,
        tenant: TenantId,
        begin: BeginDirectorySignIn<'_>,
    ) -> Result<DirectoryAttempt, AuthError> {
        let key = limit_key(begin.user_name);
        let client_address = begin.client_address;
        let email = key.as_deref();
        let mut attempt = Attempt { tenant, email, client_address, now: self.now() };
        let mut tx = self.pool().begin().await?;
        lock(&mut tx, &attempt).await?;
        lock_address(&mut tx, &attempt).await?;
        // Held until this commits: a change of the provider after this read finds the row to take.
        lock_provider(&mut tx, tenant).await?;
        let settings = self.sign_in_provider_on(&mut tx, tenant).await?;
        let Some(settings) = settings.filter(is_directory) else {
            return Err(AuthError::NoSignInProvider);
        };
        // Read again under the lock, so the attempts counted are those before this one.
        let now = self.now();
        attempt.now = now;
        delete_stale(&mut tx, tenant, now).await?;
        if let Some(refusal) = limit_refusal(&mut tx, &attempt).await? {
            record(&mut tx, &attempt, Outcome::Refused).await?;
            tx.commit().await?;
            return Err(refusal);
        }
        let Some(user_name) = key else {
            record(&mut tx, &attempt, Outcome::Failed).await?;
            tx.commit().await?;
            return Err(AuthError::InvalidCredentials(CredentialRefusal::UnusableName));
        };
        let id: i64 = sqlx::query_scalar(INSERT_UNDER_WAY)
            .bind(tenant.0)
            .bind(&user_name)
            .bind(client_address.to_string())
            .bind(now.unix_micros())
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(DirectoryAttempt { tenant, id, user_name, client_address, settings })
    }
}

fn is_directory(settings: &SignInProviderSettings) -> bool {
    matches!(settings.kind, ProviderKind::Directory(_))
}

/// Removes `tenant`'s rows under way that no longer count at `now`.
async fn delete_stale(
    conn: &mut PgConnection,
    tenant: TenantId,
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(DELETE_STALE)
        .bind(tenant.0)
        .bind(under_way_since(now).unix_micros())
        .execute(conn)
        .await?;
    Ok(())
}
