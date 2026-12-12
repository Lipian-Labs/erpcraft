// SPDX-License-Identifier: AGPL-3.0-only
//! Replace and update. The record is found (a name turned into the id once), the permission
//! asked about it as stored, and it is locked and read as it was. An update's body is the stored
//! record with the request's keys laid over it; from there both run alike: the body defaulted and
//! checked, its links turned into ids, the permission asked again with the values it will have
//! (so a record cannot be moved where the user may not write; a link naming no record and one the
//! user permissions refuse are both refused as `Invalid` naming the field, `store::link_guard`),
//! then only the columns and table fields that changed are written, the record read back as
//! stored and audited.
//!
//! Writing only what changed keeps column privileges working: the application role may update
//! only some columns of some tables (a currency's names, symbol and flag), and Postgres checks
//! the privilege of every column a statement sets, changed or not.

use erpcraft_api::{ErrorDetail, Record};
use erpcraft_core::audit::{Event, Record as AuditRecord};
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{RecordKey, Subject};
use serde_json::Value;
use sqlx::PgConnection;

use super::support::{invalid_if_any, record_name};
use crate::body::{
    CheckedBody, Identity, check_body, check_identity, detail, field_name, merge, rows_json, same,
    writable_rows,
};
use crate::defaults;
use crate::error::RecordError;
use crate::policy::{Operation, check_allowed, check_key, fixed_fields};
use crate::scope::{Key, Scope, Stored};
use crate::shape::Shape;
use crate::store::{
    LinkCheck, Resolved, Update, allow, allow_links, audit, load_record, load_single, lock,
    record_id, reload, resolve, single_facts, update, write_rows,
};

/// Whether the body replaces the record or changes some of its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    /// `PUT`: the body is the whole record.
    Replace,
    /// `PATCH`: the body holds the fields to change; a table field in it replaces all its rows.
    Update,
}

/// The record about to change, as it was.
struct Target {
    /// Its id; `None` for a single record type's record.
    id: Option<i64>,
    /// Its name (empty for a single record type's record).
    name: String,
    /// The record as stored.
    before: Record,
}

/// Replaces or updates the record `key` names with `body`.
///
/// # Errors
/// As `Records::replace` and `Records::update`.
pub(crate) async fn change(
    schema: &Schema,
    conn: &mut PgConnection,
    (scope, key, body, kind): (Scope<'_>, Key<'_>, Record, ChangeKind),
) -> Result<Stored, RecordError> {
    let shape = Shape::of(schema, scope.record_type)?;
    check_key(&shape, key)?;
    check_allowed(&shape, Operation::Change)?;
    let tenant = scope.principal.tenant_id.0;
    let target = locate(conn, schema, (&shape, scope, key)).await?;
    let body = match kind {
        ChangeKind::Replace => body,
        ChangeKind::Update => merge(&shape, &target.before, body),
    };
    let (checked, name) = plan(&shape, &target, body)?;
    let resolved = resolve(conn, &shape, (tenant, &checked)).await?;
    let base = target.id.map_or_else(RecordFacts::new_record, RecordFacts::stored);
    let operation = PermissionType::Write;
    let check = LinkCheck { scope, operation, shape: &shape, resolved: &resolved, base };
    allow_links(conn, schema, check).await?;
    let pending = Pending { target: &target, checked: &checked, name, resolved };
    write_changes(conn, &shape, (tenant, pending)).await?;
    let after = reload(conn, &shape, (tenant, target.id)).await?;
    let old = AuditRecord { name: &target.name, values: &target.before };
    let new_name = record_name(&after);
    let new = AuditRecord { name: &new_name, values: &after };
    let audit_id = target.id.unwrap_or(tenant);
    audit(conn, schema, (scope, audit_id, Event::Change { old, new })).await?;
    Ok(Stored { id: target.id, record: after })
}

/// Finds the record, asks whether the user may write it as stored, locks it and reads it.
async fn locate(
    conn: &mut PgConnection,
    schema: &Schema,
    (shape, scope, key): (&Shape<'_>, Scope<'_>, Key<'_>),
) -> Result<Target, RecordError> {
    let tenant = scope.principal.tenant_id.0;
    if shape.is_single() {
        let facts = single_facts(conn, shape, tenant).await?;
        allow(conn, schema, (scope, PermissionType::Write, Subject::New(&facts))).await?;
        lock(conn, shape, (tenant, None)).await?;
        let before = load_single(conn, shape, tenant).await?;
        return Ok(Target { id: None, name: String::new(), before });
    }
    let id = record_id(conn, shape, (tenant, key)).await?;
    let subject = Subject::Stored(RecordKey::Id(id));
    allow(conn, schema, (scope, PermissionType::Write, subject)).await?;
    lock(conn, shape, (tenant, Some(id))).await?;
    let before = load_record(conn, shape, (tenant, id)).await?;
    Ok(Target { id: Some(id), name: record_name(&before), before })
}

/// The body defaulted and checked, its `id` and `name` and fixed fields compared with the
/// record's, and the name the record will have (`None` for a single record type's record).
fn plan(
    shape: &Shape<'_>,
    target: &Target,
    mut body: Record,
) -> Result<(CheckedBody, Option<String>), RecordError> {
    defaults::apply(shape.record_type, &mut body);
    let checked = check_body(shape, &body).map_err(RecordError::Invalid)?;
    let mut details = Vec::new();
    let name = match target.id {
        None => None,
        Some(id) => {
            let name = field_name(shape, &checked).unwrap_or_else(|| target.name.clone());
            details.extend(check_identity(&body, Identity::Existing { id, name: &name }));
            Some(name)
        }
    };
    details.extend(fixed_changes(shape, &checked, &target.before));
    invalid_if_any(details)?;
    Ok((checked, name))
}

/// A detail for each fixed field whose value would change.
fn fixed_changes(shape: &Shape<'_>, checked: &CheckedBody, before: &Record) -> Vec<ErrorDetail> {
    let fixed = fixed_fields(shape);
    shape
        .columns
        .iter()
        .zip(&checked.columns)
        .filter(|(column, value)| {
            let name = column.field.name.as_str();
            fixed.contains(&name) && !same(&value.to_json(), before.get(name))
        })
        .map(|(column, _)| detail(&column.field.name, "cannot be changed"))
        .collect()
}

/// A change ready to write: the record as it was, the checked body, its new name and its
/// values ready to bind.
struct Pending<'a> {
    target: &'a Target,
    checked: &'a CheckedBody,
    name: Option<String>,
    resolved: Resolved,
}

/// Writes what changed: the columns whose values differ from the stored ones, the name, and
/// each table field whose rows differ (all its rows rewritten). Writes nothing when nothing
/// changed.
async fn write_changes(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, pending): (i64, Pending<'_>),
) -> Result<(), RecordError> {
    let Pending { target, checked, name, resolved } = pending;
    let mut columns = Vec::new();
    let mut values = Vec::new();
    let paired = shape.columns.iter().zip(&checked.columns).zip(resolved.columns);
    for ((column, value), bound) in paired {
        let unchanged =
            column.field.read_only || same(&value.to_json(), target.before.get(&column.field.name));
        if !unchanged {
            columns.push(column);
            values.push(bound);
        }
    }
    let rename = name.filter(|name| *name != target.name);
    let tables = changed_tables(shape, checked, &target.before);
    if columns.is_empty() && rename.is_none() && tables.is_empty() {
        return Ok(());
    }
    update(conn, shape, (tenant, Update { id: target.id, columns, values, rename })).await?;
    let Some(parent) = target.id else {
        return Ok(());
    };
    for (index, rows) in resolved.children.into_iter().enumerate() {
        if let (true, Some(child)) = (tables.contains(&index), shape.children.get(index)) {
            write_rows(conn, (shape, child, Operation::Change), (tenant, parent, rows)).await?;
        }
    }
    Ok(())
}

/// The positions of the writable table fields whose rows' writable fields differ from the
/// stored ones. A read-only table field is never rewritten, and a row's read-only fields are
/// not compared: a body never sets them.
fn changed_tables(shape: &Shape<'_>, checked: &CheckedBody, before: &Record) -> Vec<usize> {
    let empty = Value::Array(Vec::new());
    shape
        .children
        .iter()
        .zip(&checked.children)
        .enumerate()
        .filter(|(_, (child, rows))| {
            let stored = before.get(&child.field.name).unwrap_or(&empty);
            !child.field.read_only
                && writable_rows(child, &rows_json(child, rows)) != writable_rows(child, stored)
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shape::tests::read_only_schema;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    #[test]
    fn a_patch_of_the_parent_rewrites_no_rows_read_only_or_not() {
        let schema = read_only_schema();
        let shape = Shape::of(&schema, "job").unwrap();
        let before = record(json!({
            "id": 1, "name": "j", "code": "A",
            "lines": [{"qty": 1, "checked_by": 9}], "history": [{"note": "made"}]
        }));
        let merged = merge(&shape, &before, record(json!({"code": "B"})));
        let checked = check_body(&shape, &merged).unwrap();
        assert!(changed_tables(&shape, &checked, &before).is_empty());
    }

    #[test]
    fn rows_whose_writable_fields_change_are_rewritten() {
        let schema = read_only_schema();
        let shape = Shape::of(&schema, "job").unwrap();
        let before = record(json!({"code": "A", "lines": [{"qty": 1, "checked_by": 9}]}));
        let merged = merge(&shape, &before, record(json!({"lines": [{"qty": 2}]})));
        let checked = check_body(&shape, &merged).unwrap();
        assert_eq!(changed_tables(&shape, &checked, &before), [0]);
    }
}
