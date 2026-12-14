// SPDX-License-Identifier: AGPL-3.0-only
//! Create: the right to create on the record type asked first, the body defaulted and checked,
//! its links turned into ids (by name, or by the id its `_links` gives), the permission asked again with the new record's facts (which
//! applies the user permissions; a link naming no record and one the user permissions refuse are
//! both refused as `Invalid` naming the field, `store::link_guard`), a numbering series' values
//! filled in and its number taken, the record and its rows inserted, read back as stored, and
//! audited.
//!
//! A series number is taken only once everything that can refuse the create before the insert
//! has passed, on the caller's connection and in its transaction, so a refused create takes no
//! number and a rolled-back one gives it back (`store::series`).

use erpcraft_api::Record;
use erpcraft_core::audit::{Event, Record as AuditRecord};
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::{PermissionType, Schema};
use sqlx::PgConnection;

use super::support::{invalid_if_any, record_name, stored};
use crate::body::{Identity, check_body, check_identity, field_name};
use crate::defaults;
use crate::error::RecordError;
use crate::policy::{Naming, Operation, check_allowed, naming};
use crate::scope::{Scope, Stored};
use crate::shape::Shape;
use crate::store::{
    LinkCheck, NewName, SeriesPlan, allow_links, allow_type, audit, insert, load_record,
    prepare_series, resolve,
};

/// A new record's name as far as it is known before the insert: ready, or still to come from a
/// numbering series with this pattern.
enum NameSource<S> {
    /// Known now, or made by the database on insert.
    Ready(NewName),
    /// From a numbering series.
    Series(S),
}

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
    let mut checked = check_body(&shape, &body).map_err(RecordError::Invalid)?;
    let name = field_name(&shape, &checked);
    // A series name is not known before the insert, so a body that names the record is refused.
    invalid_if_any(check_identity(&body, Identity::New { name: name.as_deref() }))?;
    let source = name_source(naming(&shape)?, name)?;
    let resolved = resolve(conn, &shape, (tenant, &mut checked, None)).await?;
    let operation = PermissionType::Create;
    let base = RecordFacts::new_record();
    let check = LinkCheck { scope, operation, shape: &shape, resolved: &resolved, base };
    allow_links(conn, schema, check).await?;
    let new_name = match source {
        NameSource::Ready(new_name) => new_name,
        // Granted: only now are the series' values read (a caller without the right learns
        // nothing of the linked company), and the number taken, immediately before the insert.
        NameSource::Series(pattern) => {
            let series: SeriesPlan =
                prepare_series(conn, &shape, (tenant, pattern, &checked, &resolved)).await?;
            NewName::Given(series.take_name(conn, tenant).await?)
        }
    };
    let id = insert(conn, &shape, (tenant, new_name, resolved)).await?;
    let after = load_record(conn, &shape, (tenant, id)).await?;
    let name = record_name(&after.record);
    let event = Event::Create(AuditRecord { name: &name, values: &after.record });
    audit(conn, schema, (scope, id, event)).await?;
    stored(Some(id), after)
}

/// Where the new record's name comes from, given its record type's `naming` and the name a
/// field naming rule gave.
///
/// # Errors
/// [`RecordError::NotAllowedHere`] when the rule gives no name.
fn name_source<'s>(
    naming: Naming<'s>,
    name: Option<String>,
) -> Result<NameSource<&'s str>, RecordError> {
    match (naming, name) {
        (Naming::Series(pattern), _) => Ok(NameSource::Series(pattern)),
        (Naming::Random, _) => Ok(NameSource::Ready(NewName::Random)),
        (_, Some(name)) => Ok(NameSource::Ready(NewName::Given(name))),
        (_, None) => Err(RecordError::NotAllowedHere(UNNAMED)),
    }
}

/// A naming rule that gave no name (a checked body always holds the naming field, so this is a
/// definition the policy does not know).
const UNNAMED: &str = "This record type's naming rule gives no name for this record.";
