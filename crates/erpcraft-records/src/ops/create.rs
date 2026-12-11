// SPDX-License-Identifier: AGPL-3.0-only
//! Create: the right to create on the record type asked first, the body defaulted and checked,
//! its links turned into ids, the permission asked again with the new record's facts (which
//! applies the user permissions), the record and its rows inserted, read back as stored, and
//! audited.

use erpcraft_api::Record;
use erpcraft_core::audit::{Event, Record as AuditRecord};
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::Subject;
use sqlx::PgConnection;

use super::support::{invalid_if_any, record_name};
use crate::body::{Identity, check_body, check_identity, field_name};
use crate::defaults;
use crate::error::RecordError;
use crate::policy::{Naming, Operation, check_allowed, naming};
use crate::scope::{Scope, Stored};
use crate::shape::Shape;
use crate::store::{NewName, allow, allow_type, audit, insert, load_record, resolve};

/// Creates a record of `scope.record_type` from `body`.
///
/// # Errors
/// As `Records::create`.
pub(crate) async fn create(
    schema: &Schema,
    conn: &mut PgConnection,
    (scope, mut body): (Scope<'_>, Record),
) -> Result<Stored, RecordError> {
    let shape = Shape::of(schema, scope.record_type)?;
    check_allowed(&shape, Operation::Create)?;
    // Before any link name is looked up: a caller without the right learns nothing of names.
    allow_type(conn, schema, (scope, PermissionType::Create)).await?;
    let tenant = scope.principal.tenant_id.0;
    defaults::apply(shape.record_type, &mut body);
    let checked = check_body(&shape, &body).map_err(RecordError::Invalid)?;
    let name = field_name(&shape, &checked);
    invalid_if_any(check_identity(&body, Identity::New { name: name.as_deref() }))?;
    let new_name = match (naming(&shape)?, name) {
        (Naming::Random, _) => NewName::Random,
        (_, Some(name)) => NewName::Given(name),
        (_, None) => return Err(RecordError::NotAllowedHere(UNNAMED)),
    };
    let resolved = resolve(conn, &shape, (tenant, &checked)).await?;
    let facts = resolved.facts(RecordFacts::new_record());
    allow(conn, schema, (scope, PermissionType::Create, Subject::New(&facts))).await?;
    let id = insert(conn, &shape, (tenant, new_name, resolved)).await?;
    let after = load_record(conn, &shape, (tenant, id)).await?;
    let name = record_name(&after);
    let event = Event::Create(AuditRecord { name: &name, values: &after });
    audit(conn, schema, (scope, id, event)).await?;
    Ok(Stored { id: Some(id), record: after })
}

/// A naming rule that gave no name (a checked body always holds the naming field, so this is a
/// definition the policy does not know).
const UNNAMED: &str = "This record type's naming rule gives no name for this record.";
