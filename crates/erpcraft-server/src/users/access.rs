// SPDX-License-Identifier: AGPL-3.0-only
//! Who may administer which user, asked before erpcraft-auth is called, with the permission
//! calls the record store makes (`erpcraft_permissions::authorize` on the User record type), on
//! the write's own connection and inside its transaction:
//!
//! - creating needs Create on the User record type ([`may_create`]);
//! - disabling a user, and setting another user's password, need Write on that user's record
//!   ([`find_for_write`]); a user may always set their own password ([`SelfAllowed::Yes`]),
//!   proving the current one (`super::password`).
//!
//! A user the caller may not read is answered exactly as a missing one (404 `NOT_FOUND`, the
//! refusal kept for the log), as the record routes answer a write to a record the caller may not
//! read (`crate::records`, `refusal.rs`); a user they may read but not write stays a refusal
//! (403 `FORBIDDEN`).

use erpcraft_auth::{Principal, UserId};
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::PermissionType;
use erpcraft_permissions::{RecordKey, Request, Subject, authorize};
use erpcraft_records::{Key, RecordError, Stored};
use sqlx::PgConnection;

use super::paths::USER_RECORD_TYPE;
use super::stored::user_scope;
use crate::app::AppState;
use crate::respond::ServerError;

/// The id of a user of a tenant by name, read with no permission check: only to tell whether
/// the named user is the caller, or to hand the id to a reader that checks it.
const ID_BY_NAME: &str = "SELECT id FROM \"user\" WHERE tenant_id = $1 AND name = $2";

/// Whether the caller may act on their own user without Write on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelfAllowed {
    /// Yes: setting one's own password.
    Yes,
    /// No: the caller needs Write on their own user too (disabling).
    No,
}

/// The user a `{name}` route names, found for a write the caller may make.
#[derive(Debug)]
pub(crate) struct Target {
    /// The user's id.
    pub(crate) id: UserId,
    /// The user's record as the caller reads it before the write; `None` when the caller acts
    /// on themself without having to read their record.
    pub(crate) before: Option<Stored>,
    /// `true` when the user is the caller, found on the [`SelfAllowed::Yes`] path, whatever
    /// rights they also have on their own record.
    pub(crate) is_self: bool,
}

/// Refuses unless `principal` may create users.
///
/// # Errors
/// [`ServerError::Records`] with the refusal (403) or the failure underneath.
pub(crate) async fn may_create(
    state: &AppState,
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<(), ServerError> {
    let facts = RecordFacts::new_record();
    ask(state, conn, (principal, PermissionType::Create, Subject::New(&facts))).await
}

/// The user named `name`, if `principal` may write them (or it is themself and `allowed` says
/// so).
///
/// # Errors
/// [`ServerError::Hidden`] or a missing record (404) for a user the caller may not read or that
/// does not exist, [`ServerError::Records`] with the refusal (403) for one they may read but not
/// write, or the failure underneath.
pub(crate) async fn find_for_write(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, name, allowed): (Principal, &str, SelfAllowed),
) -> Result<Target, ServerError> {
    if allowed == SelfAllowed::Yes && is_self(conn, (principal, name)).await? {
        return Ok(Target { id: principal.user_id, before: None, is_self: true });
    }
    let read = state.records().read(conn, user_scope(principal), Key::Name(name)).await;
    let before = match read {
        Ok(stored) => stored,
        Err(refusal @ RecordError::Refused(_)) => return Err(ServerError::Hidden(refusal)),
        Err(other) => return Err(ServerError::Records(other)),
    };
    let id = before.id.ok_or(ServerError::Internal("a stored user has no id"))?;
    let subject = Subject::Stored(RecordKey::Id(id));
    ask(state, conn, (principal, PermissionType::Write, subject)).await?;
    Ok(Target { id: UserId(id), before: Some(before), is_self: false })
}

/// `true` when `name` is `principal`'s own user.
pub(crate) async fn is_self(
    conn: &mut PgConnection,
    (principal, name): (Principal, &str),
) -> Result<bool, ServerError> {
    let id = user_id_by_name(conn, (principal, name)).await?;
    Ok(id == Some(principal.user_id))
}

/// The id of the user named `name` in `principal`'s tenant, if there is one, read with no
/// permission check: the caller decides what the caller may learn of that user.
pub(crate) async fn user_id_by_name(
    conn: &mut PgConnection,
    (principal, name): (Principal, &str),
) -> Result<Option<UserId>, ServerError> {
    let id: Option<i64> = sqlx::query_scalar(ID_BY_NAME)
        .bind(principal.tenant_id.0)
        .bind(name)
        .fetch_optional(conn)
        .await
        .map_err(ServerError::Database)?;
    Ok(id.map(UserId))
}

/// Asks the permission check whether `principal` may do `operation` to `subject`, a user.
async fn ask(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, operation, subject): (Principal, PermissionType, Subject<'_>),
) -> Result<(), ServerError> {
    let request = Request { principal, record_type: USER_RECORD_TYPE, operation, subject };
    authorize(conn, state.records().schema(), &request)
        .await
        .map_err(|error| ServerError::Records(RecordError::from(error)))
}
