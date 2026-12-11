// SPDX-License-Identifier: AGPL-3.0-only
//! Delete: a name turned into the id once, the permission asked about the stored record, the
//! record read as it was (for the audit row), deleted with its rows, and audited.
//!
//! The record is not locked first: `SELECT … FOR NO KEY UPDATE` needs the `UPDATE` privilege,
//! which some tables grant the application role only for deleting (attachments). A change that
//! commits between the read and the delete makes the audit row's "before" one change old; a
//! server that needs it exact runs the transaction at `REPEATABLE READ` or above.

use erpcraft_core::audit::{Event, Record as AuditRecord};
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{RecordKey, Subject};
use sqlx::PgConnection;

use super::support::record_name;
use crate::error::RecordError;
use crate::policy::{Operation, check_allowed, check_key};
use crate::scope::{Key, Scope};
use crate::shape::Shape;
use crate::store::{allow, audit, delete as delete_row, load_record, record_id};

/// Deletes the record `key` names.
///
/// # Errors
/// As `Records::delete`.
pub(crate) async fn delete(
    schema: &Schema,
    conn: &mut PgConnection,
    (scope, key): (Scope<'_>, Key<'_>),
) -> Result<(), RecordError> {
    let shape = Shape::of(schema, scope.record_type)?;
    check_key(&shape, key)?;
    check_allowed(&shape, Operation::Delete)?;
    let tenant = scope.principal.tenant_id.0;
    let id = record_id(conn, &shape, (tenant, key)).await?;
    let subject = Subject::Stored(RecordKey::Id(id));
    allow(conn, schema, (scope, PermissionType::Delete, subject)).await?;
    let before = load_record(conn, &shape, (tenant, id)).await?;
    delete_row(conn, &shape, (tenant, id)).await?;
    let name = record_name(&before);
    let event = Event::Delete(AuditRecord { name: &name, values: &before });
    audit(conn, schema, (scope, id, event)).await
}
