// SPDX-License-Identifier: AGPL-3.0-only
//! Authenticating a request's access token: [`AuthService::authenticate`] for who it speaks for,
//! and [`AuthService::authenticate_session`], which also says, in the same transaction, whether
//! the tenant's rule requires the person to turn two-factor sign-in on before anything else.

use sqlx::{Postgres, Transaction};

use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::service::AuthService;
use crate::session::status::{self, TokenState};
use crate::token::{TokenHash, TokenKind};
use crate::two_factor::coverage;

/// The access token's user, its expiry in microseconds, whether its session is revoked, and
/// whether its user is enabled.
const FIND_ACCESS_TOKEN: &str = "SELECT s.user_id, \
            (extract(epoch FROM a.expires_at) * 1000000)::bigint, \
            s.revoked_at IS NOT NULL, \
            u.enabled \
       FROM access_tokens AS a \
       JOIN user_sessions AS s ON s.tenant_id = a.tenant_id AND s.id = a.session_id \
       JOIN \"user\" AS u ON u.tenant_id = s.tenant_id AND u.id = s.user_id \
      WHERE a.tenant_id = $1 AND a.token_hash = $2";

/// A signed-in person's access token, authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthenticatedSession {
    /// Who it speaks for.
    pub principal: Principal,
    /// Whether the tenant's rule requires their two-factor sign-in and it is off: until they turn
    /// it on, the session may be used for nothing but that ([`crate::TwoFactorRule`]).
    pub must_set_up_second_factor: bool,
}

impl AuthService {
    /// The tenant and user an access token speaks for, if it is one of `tenant`'s, has not
    /// expired, its session is not revoked and its user is enabled.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] saying why, or [`AuthError::Database`].
    pub async fn authenticate(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<Principal, AuthError> {
        let (tx, principal) = self.find_access_token(tenant, presented).await?;
        tx.commit().await?;
        Ok(principal)
    }

    /// As [`AuthService::authenticate`], and whether the tenant's rule leaves the session good for
    /// nothing but turning two-factor sign-in on, read in the same transaction. Read on every
    /// request, so a session older than the rule is held to it as well.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] saying why, or [`AuthError::Database`].
    pub async fn authenticate_session(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<AuthenticatedSession, AuthError> {
        let (mut tx, principal) = self.find_access_token(tenant, presented).await?;
        let must_set_up_second_factor = coverage(&mut tx, principal).await?.must_set_up();
        tx.commit().await?;
        Ok(AuthenticatedSession { principal, must_set_up_second_factor })
    }

    /// The transaction, acting for `tenant`, that found the access token `presented`, and whom it
    /// speaks for. A refused token rolls it back (it has only read).
    async fn find_access_token(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<(Transaction<'static, Postgres>, Principal), AuthError> {
        let unknown = AuthError::TokenRefused(TokenRefusal::Unknown);
        let Some(hash) = TokenHash::of_presented(TokenKind::Access, presented) else {
            return Err(unknown);
        };
        let now = self.now();
        let mut tx = self.begin(tenant).await?;
        let row: Option<(i64, i64, bool, bool)> = sqlx::query_as(FIND_ACCESS_TOKEN)
            .bind(tenant.0)
            .bind(hash.to_bytes())
            .fetch_optional(&mut *tx)
            .await?;
        let Some((user_id, expires_at, revoked, user_enabled)) = row else {
            return Err(unknown);
        };
        let state = TokenState {
            expires_at: Some(Timestamp::from_unix_micros(expires_at)),
            rotated: false,
            revoked,
            user_enabled,
        };
        status::check(Some(state), now).map_err(AuthError::TokenRefused)?;
        Ok((tx, Principal { tenant_id: tenant, user_id: UserId(user_id) }))
    }
}
