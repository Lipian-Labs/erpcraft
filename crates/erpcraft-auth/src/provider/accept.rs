// SPDX-License-Identifier: AGPL-3.0-only
//! Which user an account at the provider is, and the one-time code the client gets for them.
//!
//! - A linked account is its user, by `(issuer, subject)` alone. Its email plays no part: it may
//!   have moved to somebody else.
//! - An account with no link becomes a user's only with three things at once: the provider has
//!   verified an email equal to the user's, an administrator has opened linking for that user and
//!   the window has not ended, and the user has no link. When the administrator named the account
//!   the window is for, it must be that one too. So a user's email on another account, or
//!   an email given to somebody new, opens nothing.
//! - The user's row is locked first, then the provider's (`lock.rs`), then the link is read again
//!   under the locks. Two sign-ins racing for one link run one after the other, or meet at the
//!   table's unique keys, and one of them is refused.
//! - The link's security event is written here, by the same transaction: the user's own sign-in
//!   makes the link, and nobody else is there to write it. (erpcraft-audit, which writes the other
//!   events, depends on this crate.)
//! - A sign-in through a directory (`crate::directory`) finds its user by the same
//!   [`resolve_account`], with the directory's stable id as the subject and its mail as the email.

use sqlx::PgConnection;

use super::lock::lock_provider;
use super::types::{PendingProviderSignIn, ProviderIdentity};
use crate::clock::Timestamp;
use crate::error::{AuthError, CredentialRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::service::{AuthService, later};
use crate::sign_in::lock_user;
use crate::token::{IssuedToken, PROVIDER_CODE_LIFETIME, TokenKind};
use crate::user::Email;

/// The longest subject `provider_links.subject` holds: OpenID Connect's own limit.
const MAX_SUBJECT_CHARS: usize = 255;

/// The user of tenant `$1` linked to subject `$3` at issuer `$2`.
const FIND_LINKED: &str = "SELECT user_id FROM provider_links \
      WHERE tenant_id = $1 AND issuer = $2 AND subject = $3";

const FIND_BY_EMAIL: &str = "SELECT id FROM \"user\" WHERE tenant_id = $1 AND email = $2";

/// Links user `$2` of tenant `$1` to subject `$4` at issuer `$3`, at `$5`, only while linking is
/// open for them, and for that subject if the window names one, and their email is `$6`; nothing if
/// they, or the subject, have a link.
const LINK: &str = "INSERT INTO provider_links (tenant_id, user_id, issuer, subject, linked_at) \
     SELECT w.tenant_id, w.user_id, $3, $4, \
            'epoch'::timestamptz + $5::bigint * interval '1 microsecond' \
       FROM provider_link_windows AS w \
       JOIN \"user\" AS u ON u.tenant_id = w.tenant_id AND u.id = w.user_id \
      WHERE w.tenant_id = $1 AND w.user_id = $2 AND u.email = $6 \
        AND (w.subject IS NULL OR w.subject = $4) \
        AND w.expires_at > 'epoch'::timestamptz + $5::bigint * interval '1 microsecond' \
     ON CONFLICT DO NOTHING";

/// The event of a link: the user's own act.
const INSERT_LINK_EVENT: &str = "INSERT INTO security_events \
       (tenant_id, event, user_id, actor_user_id, provider_issuer) \
     VALUES ($1, 'provider_link_made', $2, $2, $3)";

/// Removes tenant `$1`'s codes that nobody used and that expired by `$2`: nothing else does.
const DELETE_EXPIRED_CODES: &str = "DELETE FROM provider_sign_in_codes \
      WHERE tenant_id = $1 \
        AND expires_at <= 'epoch'::timestamptz + $2::bigint * interval '1 microsecond'";

const INSERT_CODE: &str = "INSERT INTO provider_sign_in_codes \
       (tenant_id, code_hash, user_id, client_challenge, created_at, expires_at) \
     VALUES ($1, $2, $3, $4, \
             'epoch'::timestamptz + $5::bigint * interval '1 microsecond', \
             'epoch'::timestamptz + $6::bigint * interval '1 microsecond')";

/// An account at the provider in `tenant`, with its email if it is verified and shaped like one.
struct Account<'input> {
    tenant: TenantId,
    identity: &'input ProviderIdentity,
    email: Option<Email>,
}

impl AuthService {
    /// The one-time code for the user `identity` is, once the provider has answered the sign-in
    /// `pending`; links them first if their account has no link and may have one (see the module
    /// documentation). The code lives 60 seconds and works once, with the client's verifier.
    ///
    /// # Errors
    /// [`AuthError::ProviderAccountNotLinked`] when no user goes with the account,
    /// [`AuthError::NoSignInProvider`] when the tenant's issuer is no longer the one the sign-in
    /// was sent to or the identity is from, [`AuthError::InvalidCredentials`] (`UserDisabled`), or
    /// [`AuthError::Database`], [`AuthError::Random`], [`AuthError::TimeOutOfRange`].
    pub async fn accept_provider_identity(
        &self,
        pending: &PendingProviderSignIn,
        identity: &ProviderIdentity,
    ) -> Result<IssuedToken, AuthError> {
        if identity.issuer != pending.issuer {
            return Err(AuthError::NoSignInProvider);
        }
        let mut tx = self.begin(pending.tenant).await?;
        let (user, now) = self.resolve_account(&mut tx, (pending.tenant, identity)).await?;
        let challenge = &pending.client_challenge;
        let code = issue_code(&mut tx, (pending.tenant, user, now), challenge).await?;
        tx.commit().await?;
        Ok(code)
    }
}

impl AuthService {
    /// The user of `tenant` that `identity` is, linked to it now if their account has no link and
    /// may have one (see the module documentation), with their row and the provider's locked
    /// until the caller's transaction ends, and the time read once both locks are held: what a
    /// sign-in through an OpenID Connect provider and one through a directory both come to once
    /// the account is verified. The time is read after the locks, so a window that ended while
    /// this waited for them links nobody; use it for whatever follows. Writes nothing but the link
    /// and its event.
    ///
    /// # Errors
    /// [`AuthError::ProviderAccountNotLinked`] when no user goes with the account,
    /// [`AuthError::NoSignInProvider`] when the tenant's issuer is not the identity's,
    /// [`AuthError::InvalidCredentials`] (`UserDisabled`), or [`AuthError::Database`].
    pub(crate) async fn resolve_account(
        &self,
        conn: &mut PgConnection,
        (tenant, identity): (TenantId, &ProviderIdentity),
    ) -> Result<(UserId, Timestamp), AuthError> {
        let email = identity.verified_email.as_deref().and_then(|text| Email::parse(text).ok());
        let account = Account { tenant, identity, email };
        let found = match find_candidate(&mut *conn, &account).await? {
            Some(user) => {
                let principal = Principal { tenant_id: tenant, user_id: user };
                lock_user(&mut *conn, principal).await?.map(|is_enabled| (user, is_enabled))
            }
            None => None,
        };
        // Looked at even with no user found: a provider that changed is refused as that.
        let provider = lock_provider(&mut *conn, tenant).await?;
        if provider.is_none_or(|provider| provider.issuer != identity.issuer) {
            return Err(AuthError::NoSignInProvider);
        }
        let now = self.now();
        let (user, is_enabled) = found.ok_or(AuthError::ProviderAccountNotLinked)?;
        if !is_enabled {
            return Err(AuthError::InvalidCredentials(CredentialRefusal::UserDisabled));
        }
        ensure_linked(conn, &account, (user, now)).await?;
        Ok((user, now))
    }
}

/// The user linked to the account or, with no link, the one with its verified email.
async fn find_candidate(
    conn: &mut PgConnection,
    account: &Account<'_>,
) -> Result<Option<UserId>, AuthError> {
    let subject = &account.identity.subject;
    // What the table could not hold is nobody's; Postgres refuses a text with a NUL.
    let is_storable =
        (1..=MAX_SUBJECT_CHARS).contains(&subject.chars().count()) && !subject.contains('\0');
    if !is_storable {
        return Ok(None);
    }
    if let Some(user) = find_linked(&mut *conn, account).await? {
        return Ok(Some(user));
    }
    let Some(email) = &account.email else {
        return Ok(None);
    };
    let user: Option<i64> = sqlx::query_scalar(FIND_BY_EMAIL)
        .bind(account.tenant.0)
        .bind(email.as_str())
        .fetch_optional(conn)
        .await?;
    Ok(user.map(UserId))
}

/// The user linked to the account.
async fn find_linked(
    conn: &mut PgConnection,
    account: &Account<'_>,
) -> Result<Option<UserId>, AuthError> {
    let user: Option<i64> = sqlx::query_scalar(FIND_LINKED)
        .bind(account.tenant.0)
        .bind(&account.identity.issuer)
        .bind(&account.identity.subject)
        .fetch_optional(conn)
        .await?;
    Ok(user.map(UserId))
}

/// Makes sure `user`, whose row is locked, is linked to the account: as found again under the
/// locks, or by making the link if they may have one.
async fn ensure_linked(
    conn: &mut PgConnection,
    account: &Account<'_>,
    (user, now): (UserId, Timestamp),
) -> Result<(), AuthError> {
    match find_linked(&mut *conn, account).await? {
        Some(linked) if linked == user => return Ok(()),
        Some(_) => return Err(AuthError::ProviderAccountNotLinked),
        None => {}
    }
    let email = account.email.as_ref().ok_or(AuthError::ProviderAccountNotLinked)?;
    let linked = sqlx::query(LINK)
        .bind(account.tenant.0)
        .bind(user.0)
        .bind(&account.identity.issuer)
        .bind(&account.identity.subject)
        .bind(now.unix_micros())
        .bind(email.as_str())
        .execute(&mut *conn)
        .await?;
    if linked.rows_affected() == 0 {
        return Err(AuthError::ProviderAccountNotLinked);
    }
    sqlx::query(INSERT_LINK_EVENT)
        .bind(account.tenant.0)
        .bind(user.0)
        .bind(&account.identity.issuer)
        .execute(conn)
        .await?;
    Ok(())
}

/// A one-time code for `user`, bound to the client's `challenge`.
async fn issue_code(
    conn: &mut PgConnection,
    (tenant, user, now): (TenantId, UserId, Timestamp),
    challenge: &str,
) -> Result<IssuedToken, AuthError> {
    let expires_at = later(now, PROVIDER_CODE_LIFETIME)?;
    let (code, hash) = IssuedToken::generate(TokenKind::ProviderCode)?;
    sqlx::query(DELETE_EXPIRED_CODES)
        .bind(tenant.0)
        .bind(now.unix_micros())
        .execute(&mut *conn)
        .await?;
    sqlx::query(INSERT_CODE)
        .bind(tenant.0)
        .bind(hash.to_bytes())
        .bind(user.0)
        .bind(challenge)
        .bind(now.unix_micros())
        .bind(expires_at.unix_micros())
        .execute(conn)
        .await?;
    Ok(code)
}
