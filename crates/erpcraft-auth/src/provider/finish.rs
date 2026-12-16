// SPDX-License-Identifier: AGPL-3.0-only
//! Turning a one-time code into a session.
//!
//! Everything is one transaction. The code is looked up for its user, then the user's row and the
//! provider's are locked as `sign_in/recheck.rs` does, and only then is the code deleted, by the
//! statement that reads it. Removing a link deletes its codes under the same user lock, and
//! changing or removing the provider deletes them under the provider's, so a code that is still
//! there under both was made under the link there is now: one whose link went meanwhile is
//! refused, even if the user was linked again to another account.
//!
//! A code works once: a refusal commits too, so a wrong verifier spends it, and the user signs in
//! again. Only a failure of the database leaves it as it was, until it expires. Whoever comes
//! after, to disable the user, remove the link or change the provider, waits and revokes the
//! session.

use sqlx::PgConnection;
use subtle::ConstantTimeEq;

use super::lock::{LockedProvider, lock_provider};
use super::types::FinishProvider;
use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::service::{AuthService, later};
use crate::session::{SessionStart, SessionTokens, StartedWith, start_session};
use crate::sign_in::lock_user;
use crate::token::{PROVIDER_SESSION_LIFETIME, TokenHash, TokenKind};

/// Whose code of tenant `$1` hashes to `$2`.
const FIND_CODE: &str =
    "SELECT user_id FROM provider_sign_in_codes WHERE tenant_id = $1 AND code_hash = $2";

const TAKE_CODE: &str = "DELETE FROM provider_sign_in_codes \
      WHERE tenant_id = $1 AND code_hash = $2 \
     RETURNING client_challenge::text, (extract(epoch FROM expires_at) * 1000000)::bigint";

/// Whether user `$2` of tenant `$1` is linked to an account at issuer `$3`.
const IS_LINKED: &str = "SELECT EXISTS ( \
         SELECT FROM provider_links WHERE tenant_id = $1 AND user_id = $2 AND issuer = $3)";

impl AuthService {
    /// Exchanges a one-time code of `tenant`'s and the client's verifier for a session, which ends
    /// at most 12 hours from now however often it is refreshed.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`]: `Unknown` for a code never given out, used already, given with
    /// the wrong verifier or gone with its link, `Expired`, `UserDisabled`, `Revoked` when there
    /// is no link or provider. Or [`AuthError::Database`], [`AuthError::Random`],
    /// [`AuthError::TimeOutOfRange`].
    pub async fn finish_provider_sign_in(
        &self,
        tenant: TenantId,
        finish: FinishProvider<'_>,
    ) -> Result<SessionTokens, AuthError> {
        let unknown = || AuthError::TokenRefused(TokenRefusal::Unknown);
        let hash =
            TokenHash::of_presented(TokenKind::ProviderCode, finish.code).ok_or_else(unknown)?;
        let mut tx = self.begin(tenant).await?;
        let user_id = find_code(&mut tx, (tenant, &hash)).await?.ok_or_else(unknown)?;
        let principal = Principal { tenant_id: tenant, user_id };
        let is_enabled = lock_user(&mut tx, principal).await?.ok_or_else(unknown)?;
        let provider = lock_provider(&mut tx, tenant).await?;
        // Read after the locks: waiting for them may have outlasted the code.
        let now = self.now();
        let mut verdict = take_code(&mut tx, (tenant, &hash, now), finish.code_verifier).await?;
        if verdict.is_ok() {
            verdict = may_sign_in(&mut tx, (principal, is_enabled), provider).await?;
        }
        if let Err(refusal) = verdict {
            // The code stays spent.
            tx.commit().await?;
            return Err(AuthError::TokenRefused(refusal));
        }
        let started = StartedWith::Provider { ends_at: later(now, PROVIDER_SESSION_LIFETIME)? };
        let client_address = finish.client_address;
        // No second factor: the provider's own sign-in rules hold for its users.
        let start = SessionStart { principal, client_address, now, started, second_factor: None };
        let tokens = start_session(&mut tx, start).await?;
        tx.commit().await?;
        Ok(tokens)
    }
}

/// The user the code hashing to `hash` was made for, if there is such a code.
async fn find_code(
    conn: &mut PgConnection,
    (tenant, hash): (TenantId, &TokenHash),
) -> Result<Option<UserId>, AuthError> {
    let user: Option<i64> = sqlx::query_scalar(FIND_CODE)
        .bind(tenant.0)
        .bind(hash.to_bytes())
        .fetch_optional(conn)
        .await?;
    Ok(user.map(UserId))
}

/// Spends the code: whether it was still there, the verifier is the one its sign-in began with,
/// and it is in time at `now`.
async fn take_code(
    conn: &mut PgConnection,
    (tenant, hash, now): (TenantId, &TokenHash, Timestamp),
    code_verifier: &str,
) -> Result<Result<(), TokenRefusal>, AuthError> {
    let row: Option<(String, i64)> =
        sqlx::query_as(TAKE_CODE).bind(tenant.0).bind(hash.to_bytes()).fetch_optional(conn).await?;
    let Some((challenge, expires_at)) = row else {
        return Ok(Err(TokenRefusal::Unknown));
    };
    let presented = erpcraft_api::code_challenge(code_verifier);
    let is_the_clients: bool = presented.as_bytes().ct_eq(challenge.as_bytes()).into();
    if !is_the_clients {
        return Ok(Err(TokenRefusal::Unknown));
    }
    let is_in_time = now < Timestamp::from_unix_micros(expires_at);
    Ok(if is_in_time { Ok(()) } else { Err(TokenRefusal::Expired) })
}

/// Whether `principal`, whose row and whose tenant's `provider` are locked, may still sign in
/// through it.
async fn may_sign_in(
    conn: &mut PgConnection,
    (principal, is_enabled): (Principal, bool),
    provider: Option<LockedProvider>,
) -> Result<Result<(), TokenRefusal>, AuthError> {
    if !is_enabled {
        return Ok(Err(TokenRefusal::UserDisabled));
    }
    let Some(provider) = provider else {
        return Ok(Err(TokenRefusal::Revoked));
    };
    let is_linked: bool = sqlx::query_scalar(IS_LINKED)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .bind(&provider.issuer)
        .fetch_one(conn)
        .await?;
    Ok(if is_linked { Ok(()) } else { Err(TokenRefusal::Revoked) })
}
