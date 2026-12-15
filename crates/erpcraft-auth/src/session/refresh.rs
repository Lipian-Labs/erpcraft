// SPDX-License-Identifier: AGPL-3.0-only
//! Exchanging a refresh token for a new pair, with reuse detection.
//!
//! A refresh token is good for one exchange. The exchange marks it rotated and issues a new
//! access and refresh token in the same session. A rotated token presented again means two
//! parties hold the session's tokens (one of them stole it), and nobody can tell which is the
//! rightful one: the whole session is revoked, so both must sign in again (OAuth 2.0 Security
//! Best Current Practice, RFC 9700, section 4.14.2).
//!
//! The token's row is locked (`FOR UPDATE`) for the exchange, so two exchanges of one token at
//! once are one exchange and one reuse, never two new pairs.

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::service::AuthService;
use crate::session::issue::{Session, SessionTokens, issue_pair};
use crate::session::revoke::revoke_session;
use crate::session::status::{self, TokenState};
use crate::token::{TokenHash, TokenKind};

/// The refresh token's session and user, its expiry in microseconds, whether it was rotated,
/// whether its session is revoked, whether its user is enabled, and the session's end in
/// microseconds, if it has one. Locks the token's row.
const FIND_REFRESH_TOKEN: &str = "SELECT r.session_id, s.user_id, \
            (extract(epoch FROM r.expires_at) * 1000000)::bigint, \
            r.rotated_at IS NOT NULL, \
            s.revoked_at IS NOT NULL, \
            u.enabled, \
            (extract(epoch FROM s.ends_at) * 1000000)::bigint \
       FROM refresh_tokens AS r \
       JOIN user_sessions AS s ON s.tenant_id = r.tenant_id AND s.id = r.session_id \
       JOIN \"user\" AS u ON u.tenant_id = s.tenant_id AND u.id = s.user_id \
      WHERE r.tenant_id = $1 AND r.token_hash = $2 \
        FOR UPDATE OF r";

/// A row of [`FIND_REFRESH_TOKEN`].
type RefreshRow = (i64, i64, i64, bool, bool, bool, Option<i64>);

impl AuthService {
    /// A new token pair for a refresh token of `tenant`'s, which is then spent. Presenting a
    /// spent refresh token revokes its whole session. A session started through a provider keeps
    /// its end: the new pair expires by then, and nothing refreshes it afterwards.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] saying why (`Reused` after revoking the session), or
    /// [`AuthError::Database`], [`AuthError::Random`] or [`AuthError::TimeOutOfRange`].
    pub async fn refresh(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<SessionTokens, AuthError> {
        let Some(hash) = TokenHash::of_presented(TokenKind::Refresh, presented) else {
            return Err(AuthError::TokenRefused(TokenRefusal::Unknown));
        };
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let Some((session, state)) = find_refresh_token(&mut tx, tenant, hash).await? else {
            return Err(AuthError::TokenRefused(TokenRefusal::Unknown));
        };
        match status::check(Some(state), now) {
            Ok(()) => {}
            Err(TokenRefusal::Reused) => {
                revoke_session(&mut tx, session, now).await?;
                tx.commit().await?;
                return Err(AuthError::TokenRefused(TokenRefusal::Reused));
            }
            Err(refusal) => return Err(AuthError::TokenRefused(refusal)),
        }
        mark_rotated(&mut tx, (tenant, hash), now).await?;
        let tokens = issue_pair(&mut tx, session, now).await?;
        tx.commit().await?;
        Ok(tokens)
    }
}

/// The session and state of the refresh token with `hash` in `tenant`, its row locked.
async fn find_refresh_token(
    conn: &mut PgConnection,
    tenant: TenantId,
    hash: TokenHash,
) -> Result<Option<(Session, TokenState)>, AuthError> {
    let row: Option<RefreshRow> = sqlx::query_as(FIND_REFRESH_TOKEN)
        .bind(tenant.0)
        .bind(hash.to_bytes())
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|(id, user_id, expires_at, rotated, revoked, user_enabled, ends_at)| {
        let principal = Principal { tenant_id: tenant, user_id: UserId(user_id) };
        let state = TokenState {
            expires_at: Some(Timestamp::from_unix_micros(expires_at)),
            rotated,
            revoked,
            user_enabled,
        };
        let ends_at = ends_at.map(Timestamp::from_unix_micros);
        (Session { principal, id, ends_at }, state)
    }))
}

/// Marks the refresh token with `hash` in `tenant` spent at `now`.
async fn mark_rotated(
    conn: &mut PgConnection,
    (tenant, hash): (TenantId, TokenHash),
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE refresh_tokens \
            SET rotated_at = 'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
          WHERE tenant_id = $1 AND token_hash = $2",
    )
    .bind(tenant.0)
    .bind(hash.to_bytes())
    .bind(now.unix_micros())
    .execute(conn)
    .await?;
    Ok(())
}
