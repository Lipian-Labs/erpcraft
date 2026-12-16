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
//!
//! A session started through the tenant's directory must not outlive the account there: the server
//! asks the directory before such a refresh, with no transaction held. So the same query also says
//! whether the session is one (a provider session of a user linked under the tenant's `ldap:`
//! issuer), and [`AuthService::refresh_unless_directory`] stops there for one, changing nothing,
//! while every other session refreshes in that one round trip, as before.

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::directory::{DirectorySession, RefreshStep};
use crate::error::{AuthError, TokenRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::service::AuthService;
use crate::session::issue::{Session, SessionTokens, issue_pair};
use crate::session::revoke::revoke_session;
use crate::session::status::{self, TokenState};
use crate::token::{TokenHash, TokenKind};

/// The refresh token's session and user, its expiry in microseconds, whether it was rotated,
/// whether its session is revoked, whether its user is enabled, the session's end in microseconds,
/// if it has one, and, for a session started through the tenant's directory, the account's id
/// there and the issuer it is linked under. Locks the token's row.
const FIND_REFRESH_TOKEN: &str = "SELECT r.session_id, s.user_id, \
            (extract(epoch FROM r.expires_at) * 1000000)::bigint, \
            r.rotated_at IS NOT NULL, \
            s.revoked_at IS NOT NULL, \
            u.enabled, \
            (extract(epoch FROM s.ends_at) * 1000000)::bigint, \
            l.subject::text, p.issuer::text \
       FROM refresh_tokens AS r \
       JOIN user_sessions AS s ON s.tenant_id = r.tenant_id AND s.id = r.session_id \
       JOIN \"user\" AS u ON u.tenant_id = s.tenant_id AND u.id = s.user_id \
       LEFT JOIN sign_in_providers AS p \
              ON p.tenant_id = s.tenant_id AND p.kind = 'ldap' AND s.started_with = 'provider' \
       LEFT JOIN provider_links AS l \
              ON l.tenant_id = s.tenant_id AND l.user_id = s.user_id AND l.issuer = p.issuer \
      WHERE r.tenant_id = $1 AND r.token_hash = $2 \
        FOR UPDATE OF r";

/// A row of [`FIND_REFRESH_TOKEN`].
type RefreshRow = (i64, i64, i64, bool, bool, bool, Option<i64>, Option<String>, Option<String>);

/// A refresh token's session, its state, and the account at the tenant's directory the session
/// was started with, if it was.
struct Found {
    session: Session,
    state: TokenState,
    directory: Option<(String, String)>,
}

/// Whether a refresh stops for a session started through the directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Directory {
    /// Stops, changing nothing.
    Ask,
    /// Goes on: the server asked already.
    Asked,
}

impl AuthService {
    /// A new token pair for a refresh token of `tenant`'s, which is then spent. Presenting a
    /// spent refresh token revokes its whole session. A session started through a provider keeps
    /// its end: the new pair expires by then, and nothing refreshes it afterwards. For a session
    /// started through the tenant's directory, ask the directory about the account first
    /// ([`AuthService::refresh_unless_directory`]); this refreshes it whatever the directory says.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] saying why (`Reused` after revoking the session), or
    /// [`AuthError::Database`], [`AuthError::Random`] or [`AuthError::TimeOutOfRange`].
    pub async fn refresh(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<SessionTokens, AuthError> {
        match self.refresh_step(tenant, presented, Directory::Asked).await? {
            RefreshStep::Refreshed(tokens) => Ok(tokens),
            // Never given with `Directory::Asked`; a refusal rather than a panic all the same.
            RefreshStep::AskDirectory(_) => Err(AuthError::TokenRefused(TokenRefusal::Unknown)),
        }
    }

    /// As [`AuthService::refresh`], but for a token of a session started through the tenant's
    /// directory, whose account must still be there: that session is given back, nothing is
    /// changed, and the server asks the directory with no transaction held, then calls
    /// [`AuthService::refresh`] or [`AuthService::end_directory_session`]. A token that
    /// [`AuthService::refresh`] would refuse is refused here alike, a reused one revoking its
    /// session, so the directory is never asked about it.
    ///
    /// # Errors
    /// As [`AuthService::refresh`].
    pub async fn refresh_unless_directory(
        &self,
        tenant: TenantId,
        presented: &str,
    ) -> Result<RefreshStep, AuthError> {
        self.refresh_step(tenant, presented, Directory::Ask).await
    }

    /// Revokes `session`, which the tenant's directory says has ended or no longer knows: its
    /// tokens are refused from now on.
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn end_directory_session(&self, session: DirectorySession) -> Result<(), AuthError> {
        let mut tx = self.begin(session.principal.tenant_id).await?;
        let ended = Session { principal: session.principal, id: session.session_id, ends_at: None };
        revoke_session(&mut tx, ended, self.now()).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn refresh_step(
        &self,
        tenant: TenantId,
        presented: &str,
        directory: Directory,
    ) -> Result<RefreshStep, AuthError> {
        let Some(hash) = TokenHash::of_presented(TokenKind::Refresh, presented) else {
            return Err(AuthError::TokenRefused(TokenRefusal::Unknown));
        };
        let now = self.now();
        let mut tx = self.begin(tenant).await?;
        let Some(found) = find_refresh_token(&mut tx, tenant, hash).await? else {
            return Err(AuthError::TokenRefused(TokenRefusal::Unknown));
        };
        match status::check(Some(found.state), now) {
            Ok(()) => {}
            Err(TokenRefusal::Reused) => {
                revoke_session(&mut tx, found.session, now).await?;
                tx.commit().await?;
                return Err(AuthError::TokenRefused(TokenRefusal::Reused));
            }
            Err(refusal) => return Err(AuthError::TokenRefused(refusal)),
        }
        if let (Directory::Ask, Some((subject, issuer))) = (directory, found.directory) {
            // Dropped, the transaction rolls back and the token's lock goes with it.
            let session = found.session;
            let (principal, session_id) = (session.principal, session.id);
            return Ok(RefreshStep::AskDirectory(DirectorySession {
                principal,
                session_id,
                subject,
                issuer,
            }));
        }
        mark_rotated(&mut tx, (tenant, hash), now).await?;
        let tokens = issue_pair(&mut tx, found.session, now).await?;
        tx.commit().await?;
        Ok(RefreshStep::Refreshed(tokens))
    }
}

/// The session and state of the refresh token with `hash` in `tenant`, its row locked.
async fn find_refresh_token(
    conn: &mut PgConnection,
    tenant: TenantId,
    hash: TokenHash,
) -> Result<Option<Found>, AuthError> {
    let row: Option<RefreshRow> = sqlx::query_as(FIND_REFRESH_TOKEN)
        .bind(tenant.0)
        .bind(hash.to_bytes())
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|row| found_of(tenant, row)))
}

fn found_of(tenant: TenantId, row: RefreshRow) -> Found {
    let (id, user_id, expires_at, rotated, revoked, user_enabled, ends_at, subject, issuer) = row;
    let principal = Principal { tenant_id: tenant, user_id: UserId(user_id) };
    let state = TokenState {
        expires_at: Some(Timestamp::from_unix_micros(expires_at)),
        rotated,
        revoked,
        user_enabled,
    };
    let ends_at = ends_at.map(Timestamp::from_unix_micros);
    let directory = subject.zip(issuer);
    Found { session: Session { principal, id, ends_at }, state, directory }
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
