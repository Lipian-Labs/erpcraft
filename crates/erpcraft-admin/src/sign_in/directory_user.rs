// SPDX-License-Identifier: AGPL-3.0-only
//! Which user of the tenant the account `sign-in-directory check` looked up would sign in as, by the
//! rules a sign-in follows (erpcraft-auth's `provider/accept.rs`): the user linked to the account's
//! stable id, whatever its email says now; with no link, the one with its email, who is linked at
//! their first sign-in only while linking is open for them. Read only: nothing is linked or locked.

use erpcraft_auth::TenantId;
use erpcraft_directory::UserLookup;
use sqlx::PgConnection;

use crate::error::AdminError;
use crate::user::parse_email;

/// The user of tenant `$1` linked to subject `$3` at issuer `$2`.
const FIND_LINKED: &str = "SELECT u.id, u.email::text, u.enabled \
       FROM provider_links AS l \
       JOIN \"user\" AS u ON u.tenant_id = l.tenant_id AND u.id = l.user_id \
      WHERE l.tenant_id = $1 AND l.issuer = $2 AND l.subject = $3";

/// The user of tenant `$1` with email `$2`, whether they have a link, and whether linking is open
/// for them: for the account `$3` or any, and at all.
const FIND_BY_EMAIL: &str = "SELECT u.id, u.email::text, u.enabled, \
            EXISTS (SELECT FROM provider_links AS l \
                     WHERE l.tenant_id = u.tenant_id AND l.user_id = u.id), \
            EXISTS (SELECT FROM provider_link_windows AS w \
                     WHERE w.tenant_id = u.tenant_id AND w.user_id = u.id \
                       AND w.expires_at > now() \
                       AND (w.subject IS NULL OR w.subject = $3)), \
            EXISTS (SELECT FROM provider_link_windows AS w \
                     WHERE w.tenant_id = u.tenant_id AND w.user_id = u.id \
                       AND w.expires_at > now()) \
       FROM \"user\" AS u WHERE u.tenant_id = $1 AND u.email = $2";

/// A user of the tenant, as `check` shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantUser {
    /// Their id.
    pub id: i64,
    /// Their email as stored.
    pub email: String,
    /// Whether they may sign in.
    pub is_enabled: bool,
    /// How they go with the account looked up.
    pub link: AccountLink,
}

/// How a user goes with the directory account looked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountLink {
    /// They are linked to it.
    Linked,
    /// They have its email, no link, and linking is open: their first sign-in links them.
    Open,
    /// They have its email and no link, and linking is not open for them.
    Closed,
    /// They have its email and no link, and linking is open for another account alone.
    OpenForAnother,
    /// They have its email, but are linked to another account.
    Elsewhere,
}

impl TenantUser {
    /// Whether a sign-in with the account would start a session of theirs.
    pub fn can_sign_in(&self) -> bool {
        self.is_enabled && matches!(self.link, AccountLink::Linked | AccountLink::Open)
    }
}

/// The user of `tenant` that the entry `lookup` found at `issuer` would sign in as, or the one who
/// would if linking were open.
///
/// # Errors
/// [`AdminError::Database`].
pub(super) async fn user_of(
    conn: &mut PgConnection,
    (tenant, issuer): (TenantId, &str),
    lookup: &UserLookup,
) -> Result<Option<TenantUser>, AdminError> {
    if let Some(subject) = &lookup.stable_id {
        let linked: Option<(i64, String, bool)> = sqlx::query_as(FIND_LINKED)
            .bind(tenant.0)
            .bind(issuer)
            .bind(subject)
            .fetch_optional(&mut *conn)
            .await
            .map_err(AdminError::database("finding the user linked to the account"))?;
        if let Some((id, email, is_enabled)) = linked {
            return Ok(Some(TenantUser { id, email, is_enabled, link: AccountLink::Linked }));
        }
    }
    // An address the users' table could not hold belongs to no user.
    let Some(email) = lookup.email.as_deref().and_then(|email| parse_email(email).ok()) else {
        return Ok(None);
    };
    let found: Option<(i64, String, bool, bool, bool, bool)> = sqlx::query_as(FIND_BY_EMAIL)
        .bind(tenant.0)
        .bind(email.as_str())
        .bind(lookup.stable_id.as_deref())
        .fetch_optional(conn)
        .await
        .map_err(AdminError::database("finding the user with the entry's email"))?;
    Ok(found.map(|(id, email, is_enabled, is_linked, is_open, is_any_open)| {
        let link = match (is_linked, is_open, is_any_open) {
            (true, _, _) => AccountLink::Elsewhere,
            (false, true, _) => AccountLink::Open,
            (false, false, true) => AccountLink::OpenForAnother,
            (false, false, false) => AccountLink::Closed,
        };
        TenantUser { id, email, is_enabled, link }
    }))
}
