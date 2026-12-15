// SPDX-License-Identifier: AGPL-3.0-only
//! Ending sessions: signing out, and revoking every session of a user.
//!
//! Revoking a session sets its `revoked_at` once (a later revocation keeps the first time), and
//! every token of the session is refused from then on: tokens are checked against their
//! session, so none needs changing.

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{TenantId, UserId};
use crate::service::AuthService;
use crate::session::issue::Session;
use crate::token::{TokenHash, TokenKind};

/// Revokes the session of the access token with hash `$2` in tenant `$1` at time `$3`.
const SIGN_OUT_ACCESS: &str = "UPDATE user_sessions AS s \
        SET revoked_at = coalesce(s.revoked_at, \
                'epoch'::timestamptz + $3::bigint * interval '1 microsecond') \
       FROM access_tokens AS t \
      WHERE t.tenant_id = $1 AND t.token_hash = $2 \
        AND s.tenant_id = t.tenant_id AND s.id = t.session_id";

/// Revokes the session of the refresh token with hash `$2` in tenant `$1` at time `$3`.
const SIGN_OUT_REFRESH: &str = "UPDATE user_sessions AS s \
        SET revoked_at = coalesce(s.revoked_at, \
                'epoch'::timestamptz + $3::bigint * interval '1 microsecond') \
       FROM refresh_tokens AS t \
      WHERE t.tenant_id = $1 AND t.token_hash = $2 \
        AND s.tenant_id = t.tenant_id AND s.id = t.session_id";

impl AuthService {
    /// Signs out the session of an access or refresh token of `tenant`'s: every token of the
    /// session is refused from now on. A token that expired can still sign out its session.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] (`Unknown`) if it is no access or refresh token of `tenant`'s,
    /// or [`AuthError::Database`].
    pub async fn sign_out(&self, tenant: TenantId, presented: &str) -> Result<(), AuthError> {
        let unknown = AuthError::TokenRefused(TokenRefusal::Unknown);
        let (statement, kind) = match TokenKind::of(presented) {
            Some(TokenKind::Access) => (SIGN_OUT_ACCESS, TokenKind::Access),
            Some(TokenKind::Refresh) => (SIGN_OUT_REFRESH, TokenKind::Refresh),
            Some(TokenKind::ApiKey | TokenKind::AgentKey) | None => return Err(unknown),
        };
        let Some(hash) = TokenHash::of_presented(kind, presented) else {
            return Err(unknown);
        };
        let result = sqlx::query(statement)
            .bind(tenant.0)
            .bind(hash.to_bytes())
            .bind(self.now().unix_micros())
            .execute(self.pool())
            .await?;
        if result.rows_affected() == 0 {
            return Err(unknown);
        }
        Ok(())
    }
}

/// Revokes `session` at `now`.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn revoke_session(
    conn: &mut PgConnection,
    session: Session,
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE user_sessions \
            SET revoked_at = coalesce(revoked_at, \
                    'epoch'::timestamptz + $3::bigint * interval '1 microsecond') \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(session.principal.tenant_id.0)
    .bind(session.id)
    .bind(now.unix_micros())
    .execute(conn)
    .await?;
    Ok(())
}

/// Revokes every session of `user` in `tenant` that is still open, at `now`.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn revoke_user_sessions(
    conn: &mut PgConnection,
    (tenant, user): (TenantId, UserId),
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE user_sessions \
            SET revoked_at = 'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
          WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(tenant.0)
    .bind(user.0)
    .bind(now.unix_micros())
    .execute(conn)
    .await?;
    Ok(())
}
