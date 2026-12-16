// SPDX-License-Identifier: AGPL-3.0-only
//! Ending sessions: signing out, revoking every session of a user, and revoking those started in a
//! way the tenant no longer takes.
//!
//! Revoking a session sets its `revoked_at` once (a later revocation keeps the first time), and
//! every token of the session is refused from then on: tokens are checked against their
//! session, so none needs changing.

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{Principal, TenantId, UserId};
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

/// Revokes, at time `$4`, the open sessions of user `$2` of tenant `$1` but session `$3`.
const REVOKE_OTHER_SESSIONS: &str = "UPDATE user_sessions \
        SET revoked_at = greatest(created_at, \
                'epoch'::timestamptz + $4::bigint * interval '1 microsecond') \
      WHERE tenant_id = $1 AND user_id = $2 AND id <> $3 AND revoked_at IS NULL";

/// Revokes, at time `$2`, the open password sessions of tenant `$1`'s users who are not its local
/// administrators.
const REVOKE_PASSWORD_SESSIONS: &str = "UPDATE user_sessions AS s \
        SET revoked_at = greatest(s.created_at, \
                'epoch'::timestamptz + $2::bigint * interval '1 microsecond') \
      WHERE s.tenant_id = $1 AND s.started_with = 'password' AND s.revoked_at IS NULL \
        AND NOT EXISTS (SELECT FROM local_administrators AS a \
                         WHERE a.tenant_id = s.tenant_id AND a.user_id = s.user_id)";

/// Revokes, at time `$2`, the open sessions started through tenant `$1`'s provider: user `$3`'s, or
/// everybody's when `$3` is NULL.
const REVOKE_PROVIDER_SESSIONS: &str = "UPDATE user_sessions \
        SET revoked_at = greatest(created_at, \
                'epoch'::timestamptz + $2::bigint * interval '1 microsecond') \
      WHERE tenant_id = $1 AND started_with = 'provider' AND revoked_at IS NULL \
        AND ($3::bigint IS NULL OR user_id = $3::bigint)";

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
            Some(
                TokenKind::ApiKey
                | TokenKind::AgentKey
                | TokenKind::ProviderState
                | TokenKind::ProviderCode,
            )
            | None => return Err(unknown),
        };
        let Some(hash) = TokenHash::of_presented(kind, presented) else {
            return Err(unknown);
        };
        let mut tx = self.begin(tenant).await?;
        let result = sqlx::query(statement)
            .bind(tenant.0)
            .bind(hash.to_bytes())
            .bind(self.now().unix_micros())
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() == 0 {
            return Err(unknown);
        }
        tx.commit().await?;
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

/// Revokes every session of `user` in `tenant` that is still open, at `now`; never before a session
/// started: the set-up program's clock may be behind the server's.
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
            SET revoked_at = greatest(created_at, \
                    'epoch'::timestamptz + $3::bigint * interval '1 microsecond') \
          WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(tenant.0)
    .bind(user.0)
    .bind(now.unix_micros())
    .execute(conn)
    .await?;
    Ok(())
}

/// Revokes, at `now`, every open session of `principal` but `keep` (the session of the request
/// that turned two-factor sign-in on); never before a session started.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn revoke_other_sessions(
    conn: &mut PgConnection,
    (principal, keep): (Principal, i64),
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(REVOKE_OTHER_SESSIONS)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .bind(keep)
        .bind(now.unix_micros())
        .execute(conn)
        .await?;
    Ok(())
}

/// Revokes, at `now`, every open password session of `tenant` but its local administrators': what
/// turning passwords off means for those signed in. Never before a session started: the set-up
/// program's clock may be behind the server's.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn revoke_password_sessions(
    conn: &mut PgConnection,
    tenant: TenantId,
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(REVOKE_PASSWORD_SESSIONS)
        .bind(tenant.0)
        .bind(now.unix_micros())
        .execute(conn)
        .await?;
    Ok(())
}

/// Revokes, at `now`, every open session started through `tenant`'s provider, or only `user`'s;
/// never before a session started.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn revoke_provider_sessions(
    conn: &mut PgConnection,
    (tenant, user): (TenantId, Option<UserId>),
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(REVOKE_PROVIDER_SESSIONS)
        .bind(tenant.0)
        .bind(now.unix_micros())
        .bind(user.map(|user| user.0))
        .execute(conn)
        .await?;
    Ok(())
}
