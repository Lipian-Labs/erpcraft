// SPDX-License-Identifier: AGPL-3.0-only
//! The person behind a set-up step, looked at again inside its transaction: the user's row locked
//! (as a sign-in's re-check locks it, so a disable or a password reset waits or is seen), and the
//! access token the request came with still a live session of that user. Only an access token is
//! taken: an API key or an agent key is another kind of token and is refused as unknown.
//!
//! The session found is the one that stays when turning the factor on ends the user's others.

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::Principal;
use crate::session::status::{self, TokenState};
use crate::sign_in::lock_user;
use crate::token::{TokenHash, TokenKind};

/// The session of the access token of tenant `$1` hashing to `$2`: its id, its user, the token's
/// expiry in microseconds, and whether the session is revoked.
const FIND_SESSION: &str = "SELECT s.id, s.user_id, \
            (extract(epoch FROM a.expires_at) * 1000000)::bigint, \
            s.revoked_at IS NOT NULL \
       FROM access_tokens AS a \
       JOIN user_sessions AS s ON s.tenant_id = a.tenant_id AND s.id = a.session_id \
      WHERE a.tenant_id = $1 AND a.token_hash = $2";

/// The email of user `$2` of tenant `$1`.
const USER_EMAIL: &str = "SELECT email FROM \"user\" WHERE tenant_id = $1 AND id = $2";

/// Locks `principal`'s row until the caller's transaction ends and gives the id of the session of
/// `access_token`, if it is still a live session of theirs at `now`.
///
/// # Errors
/// [`AuthError::TokenRefused`] saying why the token no longer speaks for them (`Unknown` too when
/// the user is gone or the token is another user's), or [`AuthError::Database`].
pub(crate) async fn lock_caller(
    conn: &mut PgConnection,
    (principal, access_token): (Principal, &str),
    now: Timestamp,
) -> Result<i64, AuthError> {
    let unknown = || AuthError::TokenRefused(TokenRefusal::Unknown);
    let hash = TokenHash::of_presented(TokenKind::Access, access_token).ok_or_else(unknown)?;
    let user_enabled = lock_user(&mut *conn, principal).await?.ok_or_else(unknown)?;
    let row: Option<(i64, i64, i64, bool)> = sqlx::query_as(FIND_SESSION)
        .bind(principal.tenant_id.0)
        .bind(hash.to_bytes())
        .fetch_optional(conn)
        .await?;
    let Some((session, user, expires_at, revoked)) = row else {
        return Err(unknown());
    };
    if user != principal.user_id.0 {
        return Err(unknown());
    }
    let expires_at = Some(Timestamp::from_unix_micros(expires_at));
    let state = TokenState { expires_at, rotated: false, revoked, user_enabled };
    status::check(Some(state), now).map_err(AuthError::TokenRefused)?;
    Ok(session)
}

/// `principal`'s email, the label their authenticator app shows.
///
/// # Errors
/// [`AuthError::NotFound`] when they are gone, or [`AuthError::Database`].
pub(crate) async fn user_email(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<String, AuthError> {
    let email: Option<String> = sqlx::query_scalar(USER_EMAIL)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_optional(conn)
        .await?;
    email.ok_or(AuthError::NotFound)
}
