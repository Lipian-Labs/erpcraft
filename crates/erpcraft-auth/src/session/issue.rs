// SPDX-License-Identifier: AGPL-3.0-only
//! Starting a session and issuing its access and refresh tokens.
//!
//! A session is one sign-in: the family of every token pair exchanged from it. Revoking the
//! session refuses all of them at once, which is what signing out, disabling a user and reuse of
//! a refresh token do. Its `expires_at` follows its newest refresh token, so a clean-up job can
//! delete expired sessions and their tokens go with them.

use std::net::IpAddr;

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::{Principal, UserId};
use crate::service::later;
use crate::token::{ACCESS_TOKEN_LIFETIME, IssuedToken, REFRESH_TOKEN_LIFETIME, TokenKind};

/// The tokens a client gets at sign-in and at each refresh. Each token's text is shown here once
/// and never again.
#[derive(Debug)]
pub struct SessionTokens {
    /// The user signed in.
    pub user_id: UserId,
    /// Sent with each request until [`SessionTokens::access_expires_at`].
    pub access_token: IssuedToken,
    /// When the access token stops being accepted.
    pub access_expires_at: Timestamp,
    /// Exchanged once, before [`SessionTokens::refresh_expires_at`], for a new pair.
    pub refresh_token: IssuedToken,
    /// When the refresh token can no longer be exchanged.
    pub refresh_expires_at: Timestamp,
}

/// A session row: the tenant, its id and its user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Session {
    pub(crate) principal: Principal,
    pub(crate) id: i64,
}

/// What a new session starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionStart {
    pub(crate) principal: Principal,
    pub(crate) client_address: IpAddr,
    pub(crate) now: Timestamp,
}

/// Creates a session for `start.principal` and issues its first token pair.
///
/// # Errors
/// [`AuthError::Database`], [`AuthError::Random`] or [`AuthError::TimeOutOfRange`].
pub(crate) async fn start_session(
    conn: &mut PgConnection,
    start: SessionStart,
) -> Result<SessionTokens, AuthError> {
    let expires_at = later(start.now, REFRESH_TOKEN_LIFETIME)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO user_sessions (tenant_id, user_id, client_address, created_at, expires_at) \
         VALUES ($1, $2, $3::inet, \
                 'epoch'::timestamptz + $4::bigint * interval '1 microsecond', \
                 'epoch'::timestamptz + $5::bigint * interval '1 microsecond') \
         RETURNING id",
    )
    .bind(start.principal.tenant_id.0)
    .bind(start.principal.user_id.0)
    .bind(start.client_address.to_string())
    .bind(start.now.unix_micros())
    .bind(expires_at.unix_micros())
    .fetch_one(&mut *conn)
    .await?;
    issue_pair(conn, Session { principal: start.principal, id }, start.now).await
}

/// Issues a new access and refresh token for `session` at `now`, and moves the session's expiry
/// to the new refresh token's.
///
/// # Errors
/// [`AuthError::Database`], [`AuthError::Random`] or [`AuthError::TimeOutOfRange`].
pub(crate) async fn issue_pair(
    conn: &mut PgConnection,
    session: Session,
    now: Timestamp,
) -> Result<SessionTokens, AuthError> {
    let access_expires_at = later(now, ACCESS_TOKEN_LIFETIME)?;
    let refresh_expires_at = later(now, REFRESH_TOKEN_LIFETIME)?;
    let (access_token, access_hash) = IssuedToken::generate(TokenKind::Access)?;
    let (refresh_token, refresh_hash) = IssuedToken::generate(TokenKind::Refresh)?;
    for (table_insert, hash, expires_at) in [
        (INSERT_ACCESS_TOKEN, access_hash, access_expires_at),
        (INSERT_REFRESH_TOKEN, refresh_hash, refresh_expires_at),
    ] {
        sqlx::query(table_insert)
            .bind(session.principal.tenant_id.0)
            .bind(hash.to_bytes())
            .bind(session.id)
            .bind(now.unix_micros())
            .bind(expires_at.unix_micros())
            .execute(&mut *conn)
            .await?;
    }
    extend_session(conn, session, refresh_expires_at).await?;
    Ok(SessionTokens {
        user_id: session.principal.user_id,
        access_token,
        access_expires_at,
        refresh_token,
        refresh_expires_at,
    })
}

const INSERT_ACCESS_TOKEN: &str = "INSERT INTO access_tokens (tenant_id, token_hash, session_id, created_at, expires_at) \
     VALUES ($1, $2, $3, \
             'epoch'::timestamptz + $4::bigint * interval '1 microsecond', \
             'epoch'::timestamptz + $5::bigint * interval '1 microsecond')";

const INSERT_REFRESH_TOKEN: &str = "INSERT INTO refresh_tokens (tenant_id, token_hash, session_id, created_at, expires_at) \
     VALUES ($1, $2, $3, \
             'epoch'::timestamptz + $4::bigint * interval '1 microsecond', \
             'epoch'::timestamptz + $5::bigint * interval '1 microsecond')";

/// Sets the session's expiry to `expires_at`, its newest refresh token's.
async fn extend_session(
    conn: &mut PgConnection,
    session: Session,
    expires_at: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE user_sessions \
            SET expires_at = 'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(session.principal.tenant_id.0)
    .bind(session.id)
    .bind(expires_at.unix_micros())
    .execute(conn)
    .await?;
    Ok(())
}
