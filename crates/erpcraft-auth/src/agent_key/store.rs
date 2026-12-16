// SPDX-License-Identifier: AGPL-3.0-only
//! Agent keys over Postgres: one user's credentials for AI agents, stored as hashes, shown once,
//! revocable one at a time.
//!
//! - An agent key is as an API key (`crate::api_key`) but for what it opens: it is a kind of token
//!   of its own (`kag_`), in a table of its own, so whatever takes an access token or an API key
//!   refuses it, and it says whether the agent may write. That is fixed when the key is made.
//! - A key acts as its user: it is refused while the user is disabled, and permissions (#61)
//!   apply as for the user.
//! - The application role may only read the table, so making and revoking work only on a
//!   connection acting as the tables' owner, which the set-up program (erpcraft-admin) is. It
//!   uses the variants ending in `_on`, which take the caller's `Transaction`, so the key and the
//!   security event that says who made or revoked it commit together.
//! - The owner is exempt from row-level security (#21), but the variants ending in `_on` still
//!   expect the caller to have set the tenant on its transaction (`crate::set_tenant`), as every
//!   statement on a per-tenant table must under the application role.

use sqlx::{PgConnection, Postgres, Transaction};

use crate::agent_key::types::{
    AgentKey, AgentKeyOptions, NewAgentKey, RevokedAgentKey, StoredAgentKey,
};
use crate::api_key::{KeyState, ensure_usable, key_label, presented_hash};
use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{AgentKeyId, Principal, TenantId, UserId};
use crate::service::{AuthService, is_foreign_key_violation};
use crate::token::{IssuedToken, TokenKind};

const INSERT: &str = "INSERT INTO agent_keys \
       (tenant_id, user_id, label, key_hash, may_write, created_at) \
     VALUES ($1, $2, $3, $4, $5, \
             'epoch'::timestamptz + $6::bigint * interval '1 microsecond') \
     RETURNING id";

/// Revokes key `$2` of tenant `$1` at `$3` unless it is revoked already. Never before it was made:
/// a clock behind the one that made the key must not keep it alive.
const REVOKE: &str = "UPDATE agent_keys \
        SET revoked_at = greatest(created_at, \
                'epoch'::timestamptz + $3::bigint * interval '1 microsecond') \
      WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL \
      RETURNING user_id, label::text";

/// Whose key `$2` of tenant `$1` is, and its label.
const FIND: &str = "SELECT user_id, label::text FROM agent_keys WHERE tenant_id = $1 AND id = $2";

/// Every key of tenant `$1`, by id, without its hash.
const LIST: &str = "SELECT k.id, k.user_id, u.email::text, k.label::text, k.may_write, \
            (extract(epoch FROM k.created_at) * 1000000)::bigint, \
            (extract(epoch FROM k.revoked_at) * 1000000)::bigint \
       FROM agent_keys AS k \
       JOIN \"user\" AS u ON u.tenant_id = k.tenant_id AND u.id = k.user_id \
      WHERE k.tenant_id = $1 \
      ORDER BY k.id";

/// The key of tenant `$1` whose hash is `$2`: its id, its user, whether it may write, whether it is
/// revoked, and whether its user is enabled.
const AUTHENTICATE: &str = "SELECT k.id, k.user_id, k.may_write, k.revoked_at IS NOT NULL, \
            u.enabled \
       FROM agent_keys AS k \
       JOIN \"user\" AS u ON u.tenant_id = k.tenant_id AND u.id = k.user_id \
      WHERE k.tenant_id = $1 AND k.key_hash = $2";

/// A row of [`LIST`].
type ListedRow = (i64, i64, String, String, bool, i64, Option<i64>);

impl AuthService {
    /// Makes an agent key for `user` of `tenant`, labelled `label` (trimmed) so people can tell
    /// keys apart, which may change data only if `may_write`. The service's pool must act as the
    /// tables' owner.
    ///
    /// # Errors
    /// [`AuthError::InvalidAgentKeyLabel`], [`AuthError::NotFound`] if `tenant` has no such user,
    /// or [`AuthError::Database`], [`AuthError::Random`].
    pub async fn create_agent_key(
        &self,
        tenant: TenantId,
        user: UserId,
        label: &str,
        may_write: bool,
    ) -> Result<NewAgentKey, AuthError> {
        let options = AgentKeyOptions { label, may_write };
        let mut tx = self.begin(tenant).await?;
        let made = self.create_agent_key_on(&mut tx, (tenant, user), options).await?;
        tx.commit().await?;
        Ok(made)
    }

    /// As [`AuthService::create_agent_key`], inside the caller's transaction: the caller commits
    /// or rolls back. A disabled user is given a key like any other, which is refused until they
    /// are enabled; a caller that wants to refuse them looks first. After an error the caller's
    /// transaction must roll back.
    ///
    /// # Errors
    /// As [`AuthService::create_agent_key`].
    pub async fn create_agent_key_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
        options: AgentKeyOptions<'_>,
    ) -> Result<NewAgentKey, AuthError> {
        let conn: &mut PgConnection = tx;
        let label = agent_key_label(options.label).ok_or(AuthError::InvalidAgentKeyLabel)?;
        let (key, hash) = IssuedToken::generate(TokenKind::AgentKey)?;
        let inserted: Result<i64, sqlx::Error> = sqlx::query_scalar(INSERT)
            .bind(tenant.0)
            .bind(user.0)
            .bind(label)
            .bind(hash.to_bytes())
            .bind(options.may_write)
            .bind(self.now().unix_micros())
            .fetch_one(conn)
            .await;
        match inserted {
            Ok(id) => Ok(NewAgentKey { id: AgentKeyId(id), key }),
            Err(error) if is_foreign_key_violation(&error) => Err(AuthError::NotFound),
            Err(error) => Err(AuthError::Database(error)),
        }
    }

    /// Revokes agent key `key` of `tenant`: it is refused from now on. Revoking a revoked key keeps
    /// its first revocation. The service's pool must act as the tables' owner.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such key, or [`AuthError::Database`].
    pub async fn revoke_agent_key(
        &self,
        tenant: TenantId,
        key: AgentKeyId,
    ) -> Result<(), AuthError> {
        let mut tx = self.begin(tenant).await?;
        self.revoke_agent_key_on(&mut tx, (tenant, key)).await?;
        tx.commit().await?;
        Ok(())
    }

    /// As [`AuthService::revoke_agent_key`], inside the caller's transaction: the caller commits or
    /// rolls back. Says whose key it was, and whether this call is the one that revoked it.
    ///
    /// # Errors
    /// As [`AuthService::revoke_agent_key`].
    pub async fn revoke_agent_key_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, key): (TenantId, AgentKeyId),
    ) -> Result<RevokedAgentKey, AuthError> {
        let conn: &mut PgConnection = tx;
        let revoked: Option<(i64, String)> = sqlx::query_as(REVOKE)
            .bind(tenant.0)
            .bind(key.0)
            .bind(self.now().unix_micros())
            .fetch_optional(&mut *conn)
            .await?;
        if let Some((user, label)) = revoked {
            return Ok(RevokedAgentKey { user: UserId(user), label, changed: true });
        }
        let found: Option<(i64, String)> =
            sqlx::query_as(FIND).bind(tenant.0).bind(key.0).fetch_optional(conn).await?;
        let (user, label) = found.ok_or(AuthError::NotFound)?;
        Ok(RevokedAgentKey { user: UserId(user), label, changed: false })
    }

    /// Every agent key of `tenant`, revoked ones too, by id, read on the caller's connection.
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn list_agent_keys_on(
        &self,
        conn: &mut PgConnection,
        tenant: TenantId,
    ) -> Result<Vec<StoredAgentKey>, AuthError> {
        let rows: Vec<ListedRow> = sqlx::query_as(LIST).bind(tenant.0).fetch_all(conn).await?;
        Ok(rows.into_iter().map(listed).collect())
    }

    /// Who an agent key speaks for, and the key itself with whether it may write, if it is one of
    /// `tenant`'s, not revoked, and its user is enabled.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] saying why, or [`AuthError::Database`].
    pub async fn authenticate_agent_key(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<(Principal, AgentKey), AuthError> {
        let hash = presented_hash(TokenKind::AgentKey, presented)?;
        let mut tx = self.begin(tenant).await?;
        let row: Option<(i64, i64, bool, bool, bool)> = sqlx::query_as(AUTHENTICATE)
            .bind(tenant.0)
            .bind(hash.to_bytes())
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        let Some((id, user_id, may_write, revoked, user_enabled)) = row else {
            return Err(AuthError::TokenRefused(TokenRefusal::Unknown));
        };
        ensure_usable(KeyState { revoked, user_enabled }, self.now())?;
        let principal = Principal { tenant_id: tenant, user_id: UserId(user_id) };
        Ok((principal, AgentKey { id: AgentKeyId(id), may_write }))
    }
}

/// `typed` as an agent key's label: as any key's, and with no control character, since a listing
/// prints one key per line.
fn agent_key_label(typed: &str) -> Option<&str> {
    key_label(typed).filter(|label| !label.chars().any(char::is_control))
}

fn listed((id, user, email, label, may_write, created, revoked): ListedRow) -> StoredAgentKey {
    StoredAgentKey {
        id: AgentKeyId(id),
        user: UserId(user),
        email,
        label,
        may_write,
        created: Timestamp::from_unix_micros(created),
        revoked: revoked.map(Timestamp::from_unix_micros),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_holds_no_control_character() {
        assert_eq!(agent_key_label(" Ana's assistant "), Some("Ana's assistant"));
        for refused in ["", "one\ntwo", "one\ttwo", "\u{1b}[31mred"] {
            assert_eq!(agent_key_label(refused), None, "{refused:?}");
        }
    }
}
