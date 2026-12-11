// SPDX-License-Identifier: AGPL-3.0-only
//! API keys for station programs and integrations: one user's credentials that need no
//! password, stored as hashes, shown once, revocable.
//!
//! Frappe gives each user one API key and secret (`api_key`, `api_secret` on User); ERPCraft
//! gives a user any number of labelled keys, so a station can be cut off without the others.
//! A key acts as its user: it is refused while the user is disabled, and permissions (#61)
//! apply as for the user.

use erpcraft_meta::DEFAULT_DATA_LENGTH;

use crate::error::{AuthError, TokenRefusal};
use crate::ids::{ApiKeyId, Principal, TenantId, UserId};
use crate::service::{AuthService, is_foreign_key_violation};
use crate::session::status::{self, TokenState};
use crate::token::{IssuedToken, TokenHash, TokenKind};

/// A key just made: its id (to revoke it) and its text, shown here once and never again.
#[derive(Debug)]
pub struct NewApiKey {
    /// The key's id within its tenant.
    pub id: ApiKeyId,
    /// The key itself, to hand to the station or integration.
    pub key: IssuedToken,
}

impl AuthService {
    /// Makes an API key for `user` of `tenant`, labelled `label` (trimmed) so people can tell
    /// keys apart.
    ///
    /// # Errors
    /// [`AuthError::InvalidApiKeyLabel`], [`AuthError::NotFound`] if `tenant` has no such user,
    /// or [`AuthError::Database`], [`AuthError::Random`].
    pub async fn create_api_key(
        &self,
        tenant: TenantId,
        user: UserId,
        label: &str,
    ) -> Result<NewApiKey, AuthError> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > usize::from(DEFAULT_DATA_LENGTH) {
            return Err(AuthError::InvalidApiKeyLabel);
        }
        let (key, hash) = IssuedToken::generate(TokenKind::ApiKey)?;
        let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO api_keys (tenant_id, user_id, label, key_hash, created_at) \
             VALUES ($1, $2, $3, $4, \
                     'epoch'::timestamptz + $5::bigint * interval '1 microsecond') \
             RETURNING id",
        )
        .bind(tenant.0)
        .bind(user.0)
        .bind(label)
        .bind(hash.to_bytes())
        .bind(self.now().unix_micros())
        .fetch_one(self.pool())
        .await;
        match inserted {
            Ok(id) => Ok(NewApiKey { id: ApiKeyId(id), key }),
            Err(error) if is_foreign_key_violation(&error) => Err(AuthError::NotFound),
            Err(error) => Err(AuthError::Database(error)),
        }
    }

    /// Revokes API key `key` of `tenant`. Revoking a revoked key keeps its first revocation.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such key, or [`AuthError::Database`].
    pub async fn revoke_api_key(&self, tenant: TenantId, key: ApiKeyId) -> Result<(), AuthError> {
        let updated = sqlx::query(
            "UPDATE api_keys \
                SET revoked_at = coalesce(revoked_at, \
                        'epoch'::timestamptz + $3::bigint * interval '1 microsecond') \
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant.0)
        .bind(key.0)
        .bind(self.now().unix_micros())
        .execute(self.pool())
        .await?;
        if updated.rows_affected() == 0 {
            return Err(AuthError::NotFound);
        }
        Ok(())
    }

    /// The tenant and user an API key speaks for, if it is one of `tenant`'s, not revoked, and
    /// its user is enabled.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] saying why, or [`AuthError::Database`].
    pub async fn authenticate_api_key(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<Principal, AuthError> {
        let unknown = AuthError::TokenRefused(TokenRefusal::Unknown);
        let Some(hash) = TokenHash::of_presented(TokenKind::ApiKey, presented) else {
            return Err(unknown);
        };
        let row: Option<(i64, bool, bool)> = sqlx::query_as(
            "SELECT k.user_id, k.revoked_at IS NOT NULL, u.enabled \
               FROM api_keys AS k \
               JOIN \"user\" AS u ON u.tenant_id = k.tenant_id AND u.id = k.user_id \
              WHERE k.tenant_id = $1 AND k.key_hash = $2",
        )
        .bind(tenant.0)
        .bind(hash.to_bytes())
        .fetch_optional(self.pool())
        .await?;
        let Some((user_id, revoked, user_enabled)) = row else {
            return Err(unknown);
        };
        let state = TokenState { expires_at: None, rotated: false, revoked, user_enabled };
        status::check(Some(state), self.now()).map_err(AuthError::TokenRefused)?;
        Ok(Principal { tenant_id: tenant, user_id: UserId(user_id) })
    }
}
