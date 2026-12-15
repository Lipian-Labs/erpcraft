// SPDX-License-Identifier: AGPL-3.0-only
//! Turning a one-time code into a session.
//!
//! The code is deleted by the statement that reads it, committed on its own, so it works once: a
//! wrong verifier, or a failure after it, spends it too, and the user signs in again. The user is
//! then looked at again as `sign_in/recheck.rs` does, their row and the provider's locked: a user
//! disabled, a link removed or a provider changed since the code was made starts no session, and
//! one that comes after waits and revokes the session.

use sqlx::PgConnection;
use subtle::ConstantTimeEq;

use super::lock::lock_provider;
use super::types::FinishProvider;
use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::service::{AuthService, later};
use crate::session::{SessionStart, SessionTokens, StartedWith, start_session};
use crate::sign_in::lock_user;
use crate::token::{PROVIDER_SESSION_LIFETIME, TokenHash, TokenKind};

const TAKE_CODE: &str = "DELETE FROM provider_sign_in_codes \
      WHERE tenant_id = $1 AND code_hash = $2 \
     RETURNING user_id, client_challenge::text, (extract(epoch FROM expires_at) * 1000000)::bigint";

/// Whether user `$2` of tenant `$1` is linked to an account at issuer `$3`.
const IS_LINKED: &str = "SELECT EXISTS ( \
         SELECT FROM provider_links WHERE tenant_id = $1 AND user_id = $2 AND issuer = $3)";

impl AuthService {
    /// Exchanges a one-time code of `tenant`'s and the client's verifier for a session, which ends
    /// at most 12 hours from now however often it is refreshed.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`]: `Unknown` for a code never given out, used already or given
    /// with the wrong verifier, `Expired`, `UserDisabled`, `Revoked` when the link or the provider
    /// is gone. Or [`AuthError::Database`], [`AuthError::Random`], [`AuthError::TimeOutOfRange`].
    pub async fn finish_provider_sign_in(
        &self,
        tenant: TenantId,
        finish: FinishProvider<'_>,
    ) -> Result<SessionTokens, AuthError> {
        let now = self.now();
        let user_id = self.take_code((tenant, now), &finish).await?;
        let principal = Principal { tenant_id: tenant, user_id };
        let mut tx = self.pool().begin().await?;
        let verdict = recheck_linked(&mut tx, principal).await?;
        verdict.map_err(AuthError::TokenRefused)?;
        let started = StartedWith::Provider { ends_at: later(now, PROVIDER_SESSION_LIFETIME)? };
        let client_address = finish.client_address;
        let start = SessionStart { principal, client_address, now, started };
        let tokens = start_session(&mut tx, start).await?;
        tx.commit().await?;
        Ok(tokens)
    }

    /// Spends the code and gives its user, if it is one, in time, and the verifier is the one its
    /// sign-in began with.
    async fn take_code(
        &self,
        (tenant, now): (TenantId, Timestamp),
        finish: &FinishProvider<'_>,
    ) -> Result<UserId, AuthError> {
        let refused = AuthError::TokenRefused;
        let hash = TokenHash::of_presented(TokenKind::ProviderCode, finish.code)
            .ok_or_else(|| refused(TokenRefusal::Unknown))?;
        let row: Option<(i64, String, i64)> = sqlx::query_as(TAKE_CODE)
            .bind(tenant.0)
            .bind(hash.to_bytes())
            .fetch_optional(self.pool())
            .await?;
        let (user, challenge, expires_at) = row.ok_or_else(|| refused(TokenRefusal::Unknown))?;
        let presented = erpcraft_api::code_challenge(finish.code_verifier);
        let is_the_clients: bool = presented.as_bytes().ct_eq(challenge.as_bytes()).into();
        if !is_the_clients {
            return Err(refused(TokenRefusal::Unknown));
        }
        if now >= Timestamp::from_unix_micros(expires_at) {
            return Err(refused(TokenRefusal::Expired));
        }
        Ok(UserId(user))
    }
}

/// Whether `principal` may still sign in through the tenant's provider, their row and the
/// provider's locked until the caller's transaction ends.
async fn recheck_linked(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Result<(), TokenRefusal>, AuthError> {
    match lock_user(&mut *conn, principal).await? {
        Some(true) => {}
        Some(false) => return Ok(Err(TokenRefusal::UserDisabled)),
        None => return Ok(Err(TokenRefusal::Unknown)),
    }
    let Some(provider) = lock_provider(&mut *conn, principal.tenant_id).await? else {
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
