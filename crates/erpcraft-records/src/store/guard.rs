// SPDX-License-Identifier: AGPL-3.0-only
//! The two calls every operation makes besides its own SQL: the permission check before data is
//! reached ([`allow`], through `erpcraft_permissions::authorize`) and the audit row after a
//! change ([`audit`], through `erpcraft_audit::record`), both on the caller's connection.

use erpcraft_audit::{Actor, Entry};
use erpcraft_core::audit::Event;
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{Request, Subject, authorize};
use sqlx::PgConnection;

use crate::error::RecordError;
use crate::scope::Scope;

/// Refuses unless `scope.principal` may do `operation` to `subject`.
///
/// # Errors
/// [`RecordError::Refused`] with the reason, [`RecordError::NotFound`] for a stored record the
/// tenant lacks, [`RecordError::Database`].
pub(crate) async fn allow(
    conn: &mut PgConnection,
    schema: &Schema,
    (scope, operation, subject): (Scope<'_>, PermissionType, Subject<'_>),
) -> Result<(), RecordError> {
    let request =
        Request { principal: scope.principal, record_type: scope.record_type, operation, subject };
    authorize(conn, schema, &request).await.map_err(RecordError::from)
}

/// Writes the audit row of `event` on record `record_id`, acted by `scope.principal`. A single
/// record type's record has no id: it is keyed by its tenant alone, so its rows carry the
/// tenant's id.
///
/// # Errors
/// [`RecordError::Audit`]; the caller's transaction must then roll back.
pub(crate) async fn audit(
    conn: &mut PgConnection,
    schema: &Schema,
    (scope, record_id, event): (Scope<'_>, i64, Event<'_>),
) -> Result<(), RecordError> {
    let entry = Entry {
        tenant: scope.principal.tenant_id,
        actor: Actor::User(scope.principal.user_id),
        record_type: scope.record_type,
        record_id,
        event,
    };
    erpcraft_audit::record(conn, schema, &entry).await?;
    Ok(())
}
