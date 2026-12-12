// SPDX-License-Identifier: AGPL-3.0-only
//! A user as the record routes show them, and the audit rows of the user routes' changes.
//!
//! - A user is read back through the record store once the route's permission check has passed,
//!   without a second check (`Records::load_without_permission_check`), so a route answers with
//!   exactly what `GET /api/v1/users/{name}` gives (no password and no hash: neither is a field
//!   of the User record, and the hash lives in a table the application role cannot read), even
//!   to a caller with Create but not Read, or one who has just disabled themself.
//! - erpcraft-auth writes no audit rows, so the routes write them, through `erpcraft_audit`, on
//!   the write's connection, as the record store does: a create's row holds the new user, a
//!   disable's the change of `enabled`. A password is not a field of the User record, so setting
//!   one changes no field and leaves no row (erpcraft-audit writes none for a change of nothing);
//!   nothing of a password ever reaches the audit log.

use erpcraft_audit::{Actor, Entry};
use erpcraft_auth::{Principal, UserId};
use erpcraft_core::audit::{Event, Record as AuditRecord};
use erpcraft_records::{Key, RecordError, Scope, Stored};
use serde_json::Value;
use sqlx::PgConnection;

use super::paths::USER_RECORD_TYPE;
use crate::app::AppState;
use crate::respond::ServerError;

/// The field a user's name (their email) is in.
const NAME_FIELD: &str = "name";

/// The scope of a request about users: `principal`, on the User record type.
pub(crate) fn user_scope(principal: Principal) -> Scope<'static> {
    Scope { principal, record_type: USER_RECORD_TYPE }
}

/// User `id` of `principal`'s tenant, as the record routes show them, read with no permission
/// check: only once the route has authorized its change (Create, Write, or a user acting on
/// themself). Reading back as the caller would refuse a caller with Create but not Read, and a
/// user who has just disabled themself (a disabled user has no roles).
///
/// # Errors
/// [`ServerError::Records`]: a missing user or the failure underneath.
pub(crate) async fn load_user(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, id): (Principal, UserId),
) -> Result<Stored, ServerError> {
    let key = (USER_RECORD_TYPE, principal.tenant_id, id.0);
    state
        .records()
        .load_without_permission_check(conn, key)
        .await
        .map_err(ServerError::Records)
}

/// User `id` of `principal`'s tenant, read through the record store as `principal`.
///
/// # Errors
/// [`ServerError::Records`]: a refusal (403) when the caller may not read users, or the failure
/// underneath.
pub(crate) async fn read_user(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, id): (Principal, UserId),
) -> Result<Stored, ServerError> {
    state
        .records()
        .read(conn, user_scope(principal), Key::Id(id.0))
        .await
        .map_err(ServerError::Records)
}

/// Writes the audit row of the creation of `created`, acted by `principal`.
///
/// # Errors
/// [`ServerError::Records`] with [`RecordError::Audit`]; the transaction must roll back.
pub(crate) async fn audit_create(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, created): (Principal, &Stored),
) -> Result<(), ServerError> {
    let record = AuditRecord { name: name_of(created), values: &created.record };
    audit(state, conn, (principal, id_of(created)?, Event::Create(record))).await
}

/// Writes the audit row of the change from `before` to `after` of one user, acted by
/// `principal`; none when no field changed.
///
/// # Errors
/// [`ServerError::Records`] with [`RecordError::Audit`]; the transaction must roll back.
pub(crate) async fn audit_change(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, before, after): (Principal, &Stored, &Stored),
) -> Result<(), ServerError> {
    let old = AuditRecord { name: name_of(before), values: &before.record };
    let new = AuditRecord { name: name_of(after), values: &after.record };
    audit(state, conn, (principal, id_of(after)?, Event::Change { old, new })).await
}

async fn audit(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, record_id, event): (Principal, i64, Event<'_>),
) -> Result<(), ServerError> {
    let entry = Entry {
        tenant: principal.tenant_id,
        actor: Actor::User(principal.user_id),
        record_type: USER_RECORD_TYPE,
        record_id,
        event,
    };
    erpcraft_audit::record(conn, state.records().schema(), &entry)
        .await
        .map_err(|error| ServerError::Records(RecordError::Audit(error)))?;
    Ok(())
}

/// The stored user's name, empty if the record lacks one.
fn name_of(stored: &Stored) -> &str {
    stored.record.get(NAME_FIELD).and_then(Value::as_str).unwrap_or_default()
}

fn id_of(stored: &Stored) -> Result<i64, ServerError> {
    stored.id.ok_or(ServerError::Internal("a stored user has no id"))
}
