// SPDX-License-Identifier: AGPL-3.0-only
//! Replace and update. The record is found (a name turned into the id once), the permission
//! asked about it as stored, and it is locked and read as it was, with its version, which must
//! be the one the caller expects if they state one (`PreconditionFailed` otherwise, before the
//! body is checked and with nothing written). An update's body is the stored
//! record with the request's keys laid over it; from there both run alike: the body defaulted and
//! checked, its links turned into ids (by name, or by the id its `_links` gives; a link found by
//! id shows its target's current name, so it counts as changed only when the id is another), the permission asked again with the values it will have
//! (so a record cannot be moved where the user may not write; a link naming no record and one the
//! user permissions refuse are both refused as `Invalid` naming the field, `store::link_guard`),
//! then only the columns and table fields that changed are written, the record read back as
//! stored and audited. Whatever is written, the record's own row is updated too, so a change of
//! child rows alone moves the record's version on; a change of nothing writes nothing and leaves
//! the version as it was.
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

use super::link_ids::{link_moved, row_links_moved};
use super::support::{invalid_if_any, record_name, stored};
use crate::body::{
    CheckedBody, Identity, check_body, check_identity, detail, field_name, merge, rows_json, same,
    writable_rows,
};
use crate::defaults;
use crate::error::RecordError;
use crate::policy::{Operation, check_allowed, check_key, fixed_fields};
use crate::scope::{Scope, Stored, WriteTarget};
use crate::shape::Shape;
use crate::sql::SqlValue;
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

/// Replaces or updates the record `target` names with `body`, if it still has the version
/// `target` expects.
///
/// # Errors
/// As `Records::replace` and `Records::update`.
pub(crate) async fn change(
    schema: &Schema,
    conn: &mut PgConnection,
    (scope, write, body, kind): (Scope<'_>, WriteTarget<'_>, Record, ChangeKind),
) -> Result<Stored, RecordError> {
    let shape = Shape::of(schema, scope.record_type)?;
    check_key(&shape, write.key)?;
    check_allowed(&shape, Operation::Change)?;
    let tenant = scope.principal.tenant_id.0;
    let target = locate(conn, schema, (&shape, scope, write)).await?;
    let body = match kind {
        ChangeKind::Replace => body,
        ChangeKind::Update => merge(&shape, &target.before, body),
    };
    let (mut checked, name) = plan(&shape, &target, body)?;
    let resolved = resolve(conn, &shape, (tenant, &mut checked, Some(&target.before))).await?;
    let base = target.id.map_or_else(RecordFacts::new_record, RecordFacts::stored);
    let operation = PermissionType::Write;
    let check = LinkCheck { scope, operation, shape: &shape, resolved: &resolved, base };
    allow_links(conn, schema, check).await?;
    let pending = Pending { target: &target, checked: &checked, name, resolved };
    write_changes(conn, &shape, (tenant, pending)).await?;
    // The version after the write, read back in this transaction under the row's lock: moved
    // on by the update, or as it was when nothing changed and nothing was written.
    let after = reload(conn, &shape, (tenant, target.id)).await?;
    let old = AuditRecord { name: &target.name, values: &target.before };
    let new_name = record_name(&after.record);
    let new = AuditRecord { name: &new_name, values: &after.record };
    let audit_id = target.id.unwrap_or(tenant);
    audit(conn, schema, (scope, audit_id, Event::Change { old, new })).await?;
    stored(target.id, after)
}

/// Finds the record, asks whether the user may write it as stored, locks it, reads it and
/// compares its version with the one the caller expects. So a record the caller may not write
/// is refused (and, by the server, answered as missing when they may not read it either)
/// before its version is looked at, and a stale version is refused before the body is checked.
async fn locate(
    conn: &mut PgConnection,
    schema: &Schema,
    (shape, scope, write): (&Shape<'_>, Scope<'_>, WriteTarget<'_>),
) -> Result<Target, RecordError> {
    let tenant = scope.principal.tenant_id.0;
    if shape.is_single() {
        let facts = single_facts(conn, shape, tenant).await?;
        allow(conn, schema, (scope, PermissionType::Write, Subject::New(&facts))).await?;
        lock(conn, shape, (tenant, None)).await?;
        let loaded = load_single(conn, shape, tenant).await?;
        loaded.stamp.check(write.expected)?;
        return Ok(Target { id: None, name: String::new(), before: loaded.record });
    }
    let id = record_id(conn, shape, (tenant, write.key)).await?;
    let subject = Subject::Stored(RecordKey::Id(id));
    allow(conn, schema, (scope, PermissionType::Write, subject)).await?;
    lock(conn, shape, (tenant, Some(id))).await?;
    let loaded = load_record(conn, shape, (tenant, id)).await?;
    loaded.stamp.check(write.expected)?;
    Ok(Target { id: Some(id), name: record_name(&loaded.record), before: loaded.record })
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

/// Writes what changed: the columns whose values differ from the stored ones (a link's by the
/// id it resolved to, not its name), the name, and each table field whose rows differ (all its
/// rows rewritten). Writes nothing when nothing changed.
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
        let moved = link_moved(column, &bound, &target.before)
            .unwrap_or_else(|| !same(&value.to_json(), target.before.get(&column.field.name)));
        if moved && !column.field.read_only {
            columns.push(column);
            values.push(bound);
        }
    }
    let rename = name.filter(|name| *name != target.name);
    let tables = changed_tables(shape, (checked, &resolved.children), &target.before);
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
/// stored ones, or whose rows link to other records than the stored ones under the same names
/// (`resolved`, the rows' values ready to bind). A read-only table field is never rewritten,
/// and a row's read-only fields are not compared: a body never sets them.
fn changed_tables(
    shape: &Shape<'_>,
    (checked, resolved): (&CheckedBody, &[Vec<Vec<SqlValue>>]),
    before: &Record,
) -> Vec<usize> {
    let empty = Value::Array(Vec::new());
    let no_rows = Vec::new();
    shape
        .children
        .iter()
        .zip(&checked.children)
        .enumerate()
        .filter(|(index, (child, rows))| {
            let stored = before.get(&child.field.name).unwrap_or(&empty);
            let bound = resolved.get(*index).unwrap_or(&no_rows);
            !child.field.read_only
                && (writable_rows(child, &rows_json(child, rows)) != writable_rows(child, stored)
                    || row_links_moved(child, bound, stored))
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
        assert!(changed_tables(&shape, (&checked, &[]), &before).is_empty());
    }

    #[test]
    fn rows_whose_writable_fields_change_are_rewritten() {
        let schema = read_only_schema();
        let shape = Shape::of(&schema, "job").unwrap();
        let before = record(json!({"code": "A", "lines": [{"qty": 1, "checked_by": 9}]}));
        let merged = merge(&shape, &before, record(json!({"lines": [{"qty": 2}]})));
        let checked = check_body(&shape, &merged).unwrap();
        assert_eq!(changed_tables(&shape, (&checked, &[]), &before), [0]);
    }
}
