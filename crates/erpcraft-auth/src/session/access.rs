// SPDX-License-Identifier: AGPL-3.0-only
//! Authenticating a request's access token.

use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::service::AuthService;
use crate::session::status::{self, TokenState};
use crate::token::{TokenHash, TokenKind};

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
        tx.commit().await?;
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
        Ok(Principal { tenant_id: tenant, user_id: UserId(user_id) })
    }
}
