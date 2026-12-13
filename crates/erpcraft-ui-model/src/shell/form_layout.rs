// SPDX-License-Identifier: AGPL-3.0-only
//! A form's fields as its description and the user's rights make them: which are shown, which
//! may be changed, what a new record starts with, and what counts as filled in.

use erpcraft_api::{FieldAccess, FieldKind, FormField, RecordTypeDescription};
use serde_json::Value;

use crate::RecordBody;

use super::value_check::is_filled;

/// The top-level fields the user may see, in form order across the sections.
pub(super) fn visible_fields(
    description: &RecordTypeDescription,
) -> impl Iterator<Item = &FormField> {
    description
        .form_view
        .sections
        .iter()
        .flat_map(|section| section.fields.iter())
        .filter(move |field| is_visible(description, field))
}

/// The visible field `name`.
pub(super) fn find_field<'description>(
    description: &'description RecordTypeDescription,
    name: &str,
) -> Option<&'description FormField> {
    visible_fields(description).find(|field| field.name == name)
}

/// Whether the user may see `field`: a field with no access entry follows the record, which
/// the user may read since its description came.
pub(super) fn is_visible(description: &RecordTypeDescription, field: &FormField) -> bool {
    access(description, &field.name).is_none_or(|access| access.read)
}

/// Whether `field` cannot be changed: the form says so, the record may not be changed
/// (`record_may_change` is false without the right, or before the record is loaded), the
/// field's access entry says so, or its type is not edited here (a grid, a type this client
/// does not know).
pub(super) fn is_read_only(
    description: &RecordTypeDescription,
    field: &FormField,
    record_may_change: bool,
) -> bool {
    let editable_kind = !matches!(field.kind, FieldKind::Table { .. } | FieldKind::Unknown);
    let access_refuses = access(description, &field.name).is_some_and(|access| !access.write);
    field.read_only || !record_may_change || !editable_kind || access_refuses
}

/// A new record's values: `null`, a check box's default, an empty grid.
pub(super) fn blank_record(description: &RecordTypeDescription) -> RecordBody {
    visible_fields(description)
        .map(|field| {
            let value = match &field.kind {
                FieldKind::Check { default } => Value::Bool(*default),
                FieldKind::Table { .. } => Value::Array(Vec::new()),
                _ => Value::Null,
            };
            (field.name.clone(), value)
        })
        .collect()
}

/// Whether every required field the user can fill is filled, `value` giving each field's value
/// as it would be saved. A required field the user cannot change does not hold the form back:
/// the server sets it or refuses the save.
pub(super) fn required_filled(
    description: &RecordTypeDescription,
    record_may_change: bool,
    value: impl Fn(&FormField) -> Value,
) -> bool {
    visible_fields(description)
        .filter(|field| field.required && !is_read_only(description, field, record_may_change))
        .all(|field| is_filled(&value(field)))
}

/// The access entry of field `name`, if it has one.
fn access<'description>(
    description: &'description RecordTypeDescription,
    name: &str,
) -> Option<&'description FieldAccess> {
    description.fields.iter().find(|access| access.field == name)
}
