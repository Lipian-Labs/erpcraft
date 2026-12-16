// SPDX-License-Identifier: AGPL-3.0-only
//! Opening linking for a user, and removing a link: an administrator's part of tying an account at
//! the provider to a user. The link itself is made by the user's own sign-in (`accept.rs`), while
//! a window is open. Written only as the tables' owner, inside the caller's transaction. Opening
//! takes the provider's lock (`lock.rs`), so no window outlives the provider it was opened for.
//! That lock checks the tenant setting for every caller, the owner too (#21), so the caller's
//! transaction must have set the tenant (`crate::set_tenant`).

use std::time::Duration;

use sqlx::{PgConnection, Postgres, Transaction};

use super::lock::lock_provider;
use super::types::SignInProviderSettings;
use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::{Principal, TenantId, UserId};
use crate::service::{AuthService, later};
use crate::session::revoke_provider_sessions;
use crate::sign_in::lock_user;

/// The longest window linking may be opened for: 90 days.
pub const MAX_LINK_WINDOW: Duration = Duration::from_hours(2160);

/// Opens, or opens again, a window from `$2` to `$3` for user `$4` of tenant `$1`, or for every
/// one of its enabled users when `$4` is NULL; only for those with no link yet. It is for the
/// account `$5` alone, or for any when that is NULL; opening for all keeps the account a window
/// was already for, so it never lets another one in.
const OPEN: &str = "INSERT INTO provider_link_windows \
         (tenant_id, user_id, opened_at, expires_at, subject) \
     SELECT u.tenant_id, u.id, \
            'epoch'::timestamptz + $2::bigint * interval '1 microsecond', \
            'epoch'::timestamptz + $3::bigint * interval '1 microsecond', $5 \
       FROM \"user\" AS u \
      WHERE u.tenant_id = $1 AND (u.id = $4::bigint OR ($4::bigint IS NULL AND u.enabled)) \
        AND NOT EXISTS (SELECT FROM provider_links AS l \
                         WHERE l.tenant_id = u.tenant_id AND l.user_id = u.id) \
      ORDER BY u.id \
     ON CONFLICT (tenant_id, user_id) \
     DO UPDATE SET opened_at = EXCLUDED.opened_at, expires_at = EXCLUDED.expires_at, \
                   subject = CASE WHEN $4::bigint IS NULL THEN provider_link_windows.subject \
                                  ELSE EXCLUDED.subject END \
     RETURNING user_id";

const DELETE_LINK: &str = "DELETE FROM provider_links WHERE tenant_id = $1 AND user_id = $2";
const DELETE_WINDOW: &str =
    "DELETE FROM provider_link_windows WHERE tenant_id = $1 AND user_id = $2";
const DELETE_CODES: &str =
    "DELETE FROM provider_sign_in_codes WHERE tenant_id = $1 AND user_id = $2";

/// Whom linking is opened for: one user, and the one account at the provider that may become
/// theirs when the administrator named it; or everybody with no link.
#[derive(Debug, Clone, Copy)]
enum OpenFor<'a> {
    User(UserId, Option<&'a str>),
    Everybody,
}

/// One account at a provider, and the settings it was looked up with: its id means nothing at
/// another provider.
#[derive(Debug, Clone, Copy)]
pub struct AccountAt<'a> {
    /// The tenant's provider as it was when the account was looked up.
    pub provider: &'a SignInProviderSettings,
    /// The account's id there, as a sign-in gives it ([`crate::ProviderIdentity`]'s subject).
    pub subject: &'a str,
}

/// What removing a user's link found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderLinkRemoved {
    /// They had a link, and it is gone.
    pub had_link: bool,
    /// They had a window, open or past, and it is gone.
    pub had_window: bool,
}

impl AuthService {
    /// Opens linking for `user` of `tenant` for `lifetime`: until then, their first sign-in
    /// through the provider with a verified email equal to theirs makes the link. Opening it again
    /// starts the time again. Gives the end.
    ///
    /// # Errors
    /// [`AuthError::NoSignInProvider`], [`AuthError::NotFound`] if `tenant` has no such user,
    /// [`AuthError::ProviderAccountLinked`] if they have a link, [`AuthError::TimeOutOfRange`] for
    /// no time at all or more than [`MAX_LINK_WINDOW`], or [`AuthError::Database`]. The caller's
    /// transaction must then roll back.
    pub async fn open_provider_link_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
        lifetime: Duration,
    ) -> Result<Timestamp, AuthError> {
        self.open_link_of(tx, (tenant, user, None), lifetime).await
    }

    /// As [`AuthService::open_provider_link_on`], for `account` at the provider alone:
    /// another account with the user's email is not linked. For a provider where people may change
    /// their own email, such as a directory whose `mail` is theirs to write.
    ///
    /// # Errors
    /// As [`AuthService::open_provider_link_on`]; [`AuthError::NoSignInProvider`] also when the
    /// tenant's provider was changed since the account was looked up.
    pub async fn open_provider_link_for_account_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user, account): (TenantId, UserId, AccountAt<'_>),
        lifetime: Duration,
    ) -> Result<Timestamp, AuthError> {
        self.open_link_of(tx, (tenant, user, Some(account)), lifetime).await
    }

    async fn open_link_of(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user, account): (TenantId, UserId, Option<AccountAt<'_>>),
        lifetime: Duration,
    ) -> Result<Timestamp, AuthError> {
        let conn: &mut PgConnection = tx;
        let principal = Principal { tenant_id: tenant, user_id: user };
        lock_user(&mut *conn, principal).await?.ok_or(AuthError::NotFound)?;
        ensure_provider(&mut *conn, tenant).await?;
        if let Some(account) = account {
            // Read under the lock, so it holds until the window is committed.
            let current = self.sign_in_provider_on(&mut *conn, tenant).await?;
            if !current.is_some_and(|current| current.asks_as(account.provider)) {
                return Err(AuthError::NoSignInProvider);
            }
        }
        let target = (tenant, OpenFor::User(user, account.map(|account| account.subject)));
        let (opened, expires_at) = self.open_links(conn, target, lifetime).await?;
        if opened.is_empty() {
            return Err(AuthError::ProviderAccountLinked);
        }
        Ok(expires_at)
    }

    /// As [`AuthService::open_provider_link_on`] for every enabled user of `tenant` with no link;
    /// gives them and the end.
    ///
    /// # Errors
    /// As [`AuthService::open_provider_link_on`], but for the two about one user.
    pub async fn open_provider_link_for_all_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        tenant: TenantId,
        lifetime: Duration,
    ) -> Result<(Vec<UserId>, Timestamp), AuthError> {
        let conn: &mut PgConnection = tx;
        ensure_provider(&mut *conn, tenant).await?;
        self.open_links(conn, (tenant, OpenFor::Everybody), lifetime).await
    }

    /// Removes `user`'s link, closes their window and revokes the sessions they started through the
    /// provider. They can link again only once linking is opened for them again. Their row is
    /// locked first, as a sign-in locks it, so one under way ends before this or is refused.
    ///
    /// # Errors
    /// [`AuthError::NotFound`] if `tenant` has no such user, or [`AuthError::Database`]. The
    /// caller's transaction must then roll back.
    pub async fn remove_provider_link_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, user): (TenantId, UserId),
    ) -> Result<ProviderLinkRemoved, AuthError> {
        let conn: &mut PgConnection = tx;
        let principal = Principal { tenant_id: tenant, user_id: user };
        lock_user(&mut *conn, principal).await?.ok_or(AuthError::NotFound)?;
        let had_link = delete_of_user(&mut *conn, DELETE_LINK, principal).await?;
        let had_window = delete_of_user(&mut *conn, DELETE_WINDOW, principal).await?;
        delete_of_user(&mut *conn, DELETE_CODES, principal).await?;
        revoke_provider_sessions(conn, (tenant, Some(user)), self.now()).await?;
        Ok(ProviderLinkRemoved { had_link, had_window })
    }

    /// Opens linking from now for `lifetime`, for one user or all; the users, and the end.
    async fn open_links(
        &self,
        conn: &mut PgConnection,
        (tenant, whom): (TenantId, OpenFor<'_>),
        lifetime: Duration,
    ) -> Result<(Vec<UserId>, Timestamp), AuthError> {
        if lifetime.is_zero() || lifetime > MAX_LINK_WINDOW {
            return Err(AuthError::TimeOutOfRange);
        }
        let (user, subject) = match whom {
            OpenFor::User(user, subject) => (Some(user.0), subject),
            OpenFor::Everybody => (None, None),
        };
        let now = self.now();
        let expires_at = later(now, lifetime)?;
        let opened: Vec<i64> = sqlx::query_scalar(OPEN)
            .bind(tenant.0)
            .bind(now.unix_micros())
            .bind(expires_at.unix_micros())
            .bind(user)
            .bind(subject)
            .fetch_all(conn)
            .await?;
        Ok((opened.into_iter().map(UserId).collect(), expires_at))
    }
}

/// Makes sure `tenant` has a provider, and keeps it until the caller's transaction ends: a removal
/// or a change waits, and then deletes the windows this one opened.
async fn ensure_provider(conn: &mut PgConnection, tenant: TenantId) -> Result<(), AuthError> {
    lock_provider(conn, tenant).await?.map(|_| ()).ok_or(AuthError::NoSignInProvider)
}

/// Runs `statement`, a delete of what one user has; whether they had any.
async fn delete_of_user(
    conn: &mut PgConnection,
    statement: &'static str,
    principal: Principal,
) -> Result<bool, AuthError> {
    let done = sqlx::query(statement)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .execute(conn)
        .await?;
    Ok(done.rows_affected() > 0)
}
