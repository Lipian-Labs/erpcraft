// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/version/version.py,
// frappe/model/document.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`Diff`]: the changes one operation made to a record, a port of Frappe's `get_diff`
//! (`version.py`) and of when `Document.save_version` (`document.py`) writes a version.
//!
//! - Fields are compared in form order, by the record type's definition only. A missing key and
//!   `null` are the same; for a link or a date, so is `""` (Frappe compares links as text and
//!   takes an empty date for `None`).
//! - A table field's rows are compared by position: the rows both sides have are compared field
//!   by field, extra rows on the new side are added, extra rows on the old side removed.
//! - The record's name is compared last, as Frappe compares `name` after the fields. Frappe also
//!   compares `docstatus`; ERPCraft has no document states yet, so submit and cancel are the
//!   operation itself.
//! - Frappe writes no version when nothing changed (`get_diff` returns `None`), and none for a
//!   new document unless it came from an import. ERPCraft follows the first rule for a change
//!   and records every create, delete, submit and cancel, with the values a created record
//!   starts with and a deleted one ended with: the issue (#62) asks for every operation.
//! - Frappe formats values for display and swaps a link for its title before storing them;
//!   ERPCraft stores the values as given, and leaves display to the reader.

use erpcraft_meta::{Field, FieldKind, NamingRule, RecordKind, RecordType, Schema};
use serde_json::Value;

use super::changes::{Changes, FieldChange, RowChange, RowKind};
use super::error::AuditError;
use super::event::{Event, Operation, Values};

/// The field the record's name is kept under in [`Changes::fields`] (no field may be called
/// `name`: it is reserved for the record's name).
const NAME_FIELD: &str = "name";

/// Diffs for one standalone record type of a schema.
#[derive(Debug, Clone, Copy)]
pub struct Diff<'s> {
    schema: &'s Schema,
    record_type: &'s RecordType,
}

/// How much of a field the audit log may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Privacy {
    /// Its name and values.
    Open,
    /// Its name only, as "changed".
    Personal,
    /// Nothing at all.
    Secret,
}

impl Privacy {
    fn of(field: &Field) -> Self {
        if field.sensitive {
            Self::Secret
        } else if field.personal {
            Self::Personal
        } else {
            Self::Open
        }
    }

    /// The stricter of two.
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Secret, _) | (_, Self::Secret) => Self::Secret,
            (Self::Personal, _) | (_, Self::Personal) => Self::Personal,
            (Self::Open, Self::Open) => Self::Open,
        }
    }
}

impl<'s> Diff<'s> {
    /// Diffs for `record_type` of `schema`.
    ///
    /// # Errors
    /// [`AuditError::UnknownRecordType`] if the schema has no standalone record type of that
    /// name.
    pub fn new(schema: &'s Schema, record_type: &str) -> Result<Self, AuditError> {
        match schema.get(record_type) {
            Some(found) if !found.is_child() => Ok(Self { schema, record_type: found }),
            _ => Err(AuditError::UnknownRecordType(record_type.to_owned())),
        }
    }

    /// The record type diffed.
    pub fn record_type(&self) -> &'s RecordType {
        self.record_type
    }

    /// What `event` changed, or `None` for a change that changed nothing (no audit row).
    ///
    /// # Errors
    /// [`AuditError::UnknownRecordType`] if a table field's child record type is missing, or
    /// [`AuditError::NotRows`] and [`AuditError::NotARow`] for a table field's value that is not
    /// an array of objects.
    pub fn changes(&self, event: &Event<'_>) -> Result<Option<Changes>, AuditError> {
        let sides = (event.before().map(|r| r.values), event.after().map(|r| r.values));
        let mut changes = Changes::default();
        for field in self.record_type.fields() {
            let privacy = Privacy::of(field);
            if privacy == Privacy::Secret {
                continue;
            }
            if let FieldKind::Table { child } = &field.kind {
                self.table_changes((field, child.as_str(), privacy), sides, &mut changes.rows)?;
            } else if let Some(change) = field_change(field, privacy, values_of(field, sides)) {
                changes.fields.push(change);
            }
        }
        let names = (event.before().map(|r| r.name), event.after().map(|r| r.name));
        if let Some(change) = self.name_change(names) {
            changes.fields.push(change);
        }
        if changes.is_empty() && event.operation() == Operation::Change {
            return Ok(None);
        }
        Ok(Some(changes))
    }

    /// The record's name as the audit row may keep it: `None` when the name is the value of a
    /// personal or sensitive field (a user is named by their email).
    pub fn record_name<'e>(&self, event: &Event<'e>) -> Option<&'e str> {
        if self.name_privacy() == Privacy::Open { Some(event.name()) } else { None }
    }

    /// How private the record's name is: as private as its naming field.
    fn name_privacy(&self) -> Privacy {
        match &self.record_type.kind {
            RecordKind::Standalone { naming: NamingRule::Field { field } } => {
                self.record_type.field(field).map_or(Privacy::Open, Privacy::of)
            }
            _ => Privacy::Open,
        }
    }

    /// The name's change, if it changed (from nothing, for a create; to nothing, for a delete).
    fn name_change(&self, (old, new): (Option<&str>, Option<&str>)) -> Option<FieldChange> {
        if old == new {
            return None;
        }
        let field = NAME_FIELD.to_owned();
        match self.name_privacy() {
            Privacy::Secret => None,
            Privacy::Personal => Some(FieldChange::Personal { field }),
            Privacy::Open => {
                let text = |name: Option<&str>| name.map_or(Value::Null, Value::from);
                Some(FieldChange::Value { field, old: text(old), new: text(new) })
            }
        }
    }

    /// Appends the row changes of table field `field` (holding rows of `child`) to `out`.
    fn table_changes(
        &self,
        (field, child, privacy): (&Field, &str, Privacy),
        (old, new): (Option<&Values>, Option<&Values>),
        out: &mut Vec<RowChange>,
    ) -> Result<(), AuditError> {
        let child_type = self
            .schema
            .get(child)
            .ok_or_else(|| AuditError::UnknownRecordType(child.to_owned()))?;
        let old_rows = rows_of(field, old)?;
        let new_rows = rows_of(field, new)?;
        let longest = old_rows.len().max(new_rows.len());
        for (idx, position) in (1_u32..).zip(0..longest) {
            let pair = (old_rows.get(position), new_rows.get(position));
            let row = match pair {
                (Some(_), Some(_)) => RowKind::Changed,
                (None, Some(_)) => RowKind::Added,
                (Some(_), None) | (None, None) => RowKind::Removed,
            };
            let rows = (as_row(field, idx, pair.0)?, as_row(field, idx, pair.1)?);
            let fields = row_fields(child_type, privacy, rows);
            if row != RowKind::Changed || !fields.is_empty() {
                out.push(RowChange { table: field.name.clone(), idx, row, fields });
            }
        }
        Ok(())
    }
}

/// The changed fields of one row of `child_type`, each at least as private as `table_privacy`.
fn row_fields(
    child_type: &RecordType,
    table_privacy: Privacy,
    (old, new): (Option<&Values>, Option<&Values>),
) -> Vec<FieldChange> {
    child_type
        .fields()
        .filter_map(|field| {
            let privacy = Privacy::of(field).and(table_privacy);
            if privacy == Privacy::Secret {
                return None;
            }
            field_change(field, privacy, values_of(field, (old, new)))
        })
        .collect()
}

/// The change of one field from `old` to `new`, if its values differ.
fn field_change(
    field: &Field,
    privacy: Privacy,
    (old, new): (Option<&Value>, Option<&Value>),
) -> Option<FieldChange> {
    let old = normalised(field, old);
    let new = normalised(field, new);
    if old == new {
        return None;
    }
    let name = field.name.clone();
    match privacy {
        Privacy::Secret => None,
        Privacy::Personal => Some(FieldChange::Personal { field: name }),
        Privacy::Open => Some(FieldChange::Value { field: name, old, new }),
    }
}

/// The values `field` holds on each side.
fn values_of<'v>(
    field: &Field,
    (old, new): (Option<&'v Values>, Option<&'v Values>),
) -> (Option<&'v Value>, Option<&'v Value>) {
    (old.and_then(|v| v.get(&field.name)), new.and_then(|v| v.get(&field.name)))
}

/// `value` with "no value" written one way: `null` for a missing key, and for `""` in a link or
/// a date.
fn normalised(field: &Field, value: Option<&Value>) -> Value {
    match value {
        None => Value::Null,
        Some(Value::String(text))
            if text.is_empty()
                && matches!(field.kind, FieldKind::Link { .. } | FieldKind::Date) =>
        {
            Value::Null
        }
        Some(value) => value.clone(),
    }
}

/// The rows table field `field` holds in `values`: none for a missing key or `null`.
fn rows_of<'v>(field: &Field, values: Option<&'v Values>) -> Result<&'v [Value], AuditError> {
    match values.and_then(|v| v.get(&field.name)) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(rows)) => Ok(rows.as_slice()),
        Some(_) => Err(AuditError::NotRows { field: field.name.clone() }),
    }
}

/// Row `idx` of table field `field` as an object, if there is one.
fn as_row<'v>(
    field: &Field,
    idx: u32,
    row: Option<&'v Value>,
) -> Result<Option<&'v Values>, AuditError> {
    match row {
        None => Ok(None),
        Some(Value::Object(values)) => Ok(Some(values)),
        Some(_) => Err(AuditError::NotARow { field: field.name.clone(), idx }),
    }
}
