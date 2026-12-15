// SPDX-License-Identifier: AGPL-3.0-only
//! The two calls every operation makes besides its own SQL: the permission check before data is
//! reached ([`allow`], through `erpcraft_permissions::authorize`) and the audit row after a
//! change ([`audit`], through `erpcraft_audit::record`), both on the caller's connection.

use erpcraft_audit::{Actor, Entry};
use erpcraft_core::audit::Event;
use erpcraft_core::permissions::Refusal;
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

/// Refuses unless `scope.principal`'s roles grant `operation` on the record type at all, before
/// anything about a particular record (its link names) is looked up.
///
/// `erpcraft_core`'s decision answers a change asked about the record type alone with
/// [`Refusal::RecordNeeded`], and only after it has found a rule granting it (a missing rule is
/// [`Refusal::NoRule`], a submit on a type that is not submittable `NotSubmittable`). So here
/// `RecordNeeded` means "granted on the type, now decide on the record", which the later check
/// with the record's facts does.
///
/// # Errors
/// [`RecordError::Refused`] with every reason but `RecordNeeded`, [`RecordError::Database`].
pub(crate) async fn allow_type(
    conn: &mut PgConnection,
    schema: &Schema,
    (scope, operation): (Scope<'_>, PermissionType),
) -> Result<(), RecordError> {
    match allow(conn, schema, (scope, operation, Subject::RecordType)).await {
        Err(RecordError::Refused(Refusal::RecordNeeded)) => Ok(()),
        other => other,
    }
}

/// Writes the audit row of `event` on record `record_id`, acted by `scope.principal`, through the
/// agent key `scope.agent` if any. A single record type's record has no id: it is keyed by its
/// tenant alone, so its rows carry the tenant's id.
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
        agent: scope.agent,
        record_type: scope.record_type,
        record_id,
        event,
    };
    erpcraft_audit::record(conn, schema, &entry).await?;
    Ok(())
}
