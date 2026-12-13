// SPDX-License-Identifier: AGPL-3.0-only
//! The descriptions of record types on the wire, from the checked schema and the caller's rights
//! on each type: a [`RecordTypeSummary`] for the list, a [`RecordTypeDescription`] for one.
//!
//! Each field's access follows the record type's rights: ERPCraft has no field-level rules yet
//! (Frappe's `permlevel` is left out), so a field may be read with the record type's read, and
//! written with its write unless the definition marks it read-only (set by ERPCraft, never by a
//! user). When field levels come, they narrow these entries; the wire shape stays.

use std::collections::HashMap;

use erpcraft_api::{FieldAccess, RecordTypeDescription, RecordTypeKind, RecordTypeSummary, Rights};
use erpcraft_core::permissions::TypeRights;
use erpcraft_meta::PermissionType::{
    Amend, Cancel, Create, Delete, Export, Read, Report, Submit, Write,
};
use erpcraft_meta::{API_PREFIX, PermissionSet, RecordType, Schema, form_view, list_view, routes};

use super::views::{wire_form_view, wire_list_view};
use crate::respond::ServerError;

/// The segment of each standalone and single record type's routes after `/api/v1/`
/// (`companies`, `tenant-settings`), by record type, as the record routes are mounted.
///
/// # Errors
/// [`ServerError::Meta`] if the schema's routes can't be described (never, for a schema the
/// server started with).
pub(crate) fn route_segments(schema: &Schema) -> Result<HashMap<String, String>, ServerError> {
    let prefix = format!("{API_PREFIX}/");
    let mut segments = HashMap::new();
    for set in routes(schema).map_err(ServerError::Meta)? {
        let path = set.collection_path.unwrap_or(set.item_path);
        let segment = path
            .strip_prefix(&prefix)
            .ok_or(ServerError::Internal("a record route is not under the API prefix"))?;
        segments.insert(set.record_type, segment.to_owned());
    }
    Ok(segments)
}

/// The list entry of `record_type`, on which the caller has `rights`.
///
/// # Errors
/// [`ServerError::Internal`] if `segments` lacks the record type.
pub(crate) fn summary(
    record_type: &RecordType,
    rights: TypeRights,
    segments: &HashMap<String, String>,
) -> Result<RecordTypeSummary, ServerError> {
    Ok(RecordTypeSummary {
        name: record_type.name.clone(),
        label: record_type.label.clone(),
        path: segment_of(record_type, segments)?,
        kind: kind_of(record_type),
        rights: wire_rights(rights.granted),
        owner_only: wire_rights(rights.owner_only),
    })
}

/// The description of `record_type`, on which the caller has `rights`: its views (no list for a
/// single record type) and each top-level field's access.
///
/// # Errors
/// [`ServerError::Meta`] if a view can't be made (never, for a checked schema), and
/// [`ServerError::Internal`] if `segments` lacks the record type.
pub(crate) fn description(
    schema: &Schema,
    (record_type, rights): (&RecordType, TypeRights),
    segments: &HashMap<String, String>,
) -> Result<RecordTypeDescription, ServerError> {
    let list = if record_type.is_single() {
        None
    } else {
        Some(wire_list_view(list_view(schema, &record_type.name).map_err(ServerError::Meta)?))
    };
    let form = wire_form_view(form_view(schema, &record_type.name).map_err(ServerError::Meta)?);
    Ok(RecordTypeDescription {
        name: record_type.name.clone(),
        label: record_type.label.clone(),
        path: segment_of(record_type, segments)?,
        kind: kind_of(record_type),
        rights: wire_rights(rights.granted),
        owner_only: wire_rights(rights.owner_only),
        list_view: list,
        form_view: form,
        fields: field_access(record_type, rights.granted),
    })
}

/// Each top-level field of `record_type`, in form order, as the record type's `granted` rights
/// allow it.
fn field_access(record_type: &RecordType, granted: PermissionSet) -> Vec<FieldAccess> {
    let read = granted.contains(Read);
    let write = granted.contains(Write);
    record_type
        .fields()
        .map(|field| FieldAccess {
            field: field.name.clone(),
            read,
            write: write && !field.read_only,
        })
        .collect()
}

fn segment_of(
    record_type: &RecordType,
    segments: &HashMap<String, String>,
) -> Result<String, ServerError> {
    segments
        .get(&record_type.name)
        .cloned()
        .ok_or(ServerError::Internal("a record type has no record routes"))
}

/// Standalone or single; child record types are never described on their own.
fn kind_of(record_type: &RecordType) -> RecordTypeKind {
    if record_type.is_single() { RecordTypeKind::Single } else { RecordTypeKind::Standalone }
}

/// `set` as the wire's flags.
fn wire_rights(set: PermissionSet) -> Rights {
    Rights {
        read: set.contains(Read),
        write: set.contains(Write),
        create: set.contains(Create),
        delete: set.contains(Delete),
        submit: set.contains(Submit),
        cancel: set.contains(Cancel),
        amend: set.contains(Amend),
        report: set.contains(Report),
        export: set.contains(Export),
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_meta::{Field, NamingRule};

    use super::*;

    fn thing() -> RecordType {
        RecordType::standalone("odd_thing", "Odd Thing", NamingRule::Custom).section(
            None,
            vec![Field::data("title", "Title"), Field::int("counter", "Counter").read_only()],
        )
    }

    #[test]
    fn route_segments_are_the_mounted_paths_after_the_prefix() {
        let schema = erpcraft_core::platform_schema().unwrap();
        let segments = route_segments(&schema).unwrap();
        assert_eq!(segments.get("company").map(String::as_str), Some("companies"));
        assert_eq!(segments.get("tenant_settings").map(String::as_str), Some("tenant-settings"));
        assert_eq!(segments.get("user_permission").map(String::as_str), Some("user-permissions"));
        assert_eq!(segments.get("has_role"), None);
    }

    #[test]
    fn a_read_only_field_is_never_writable_and_reading_follows_the_record() {
        let writer = PermissionSet::of(&[Read, Write]);
        let access = field_access(&thing(), writer);
        let expected = vec![
            FieldAccess { field: "title".to_owned(), read: true, write: true },
            FieldAccess { field: "counter".to_owned(), read: true, write: false },
        ];
        assert_eq!(access, expected);
        let reader = field_access(&thing(), PermissionSet::of(&[Read]));
        assert!(reader.iter().all(|entry| entry.read && !entry.write), "{reader:?}");
    }

    #[test]
    fn rights_name_each_permission_type_they_hold() {
        let rights = wire_rights(PermissionSet::of(&[Read, Report, Export]));
        let expected = Rights { read: true, report: true, export: true, ..Rights::default() };
        assert_eq!(rights, expected);
        assert_eq!(
            wire_rights(PermissionSet::all()),
            Rights {
                read: true,
                write: true,
                create: true,
                delete: true,
                submit: true,
                cancel: true,
                amend: true,
                report: true,
                export: true,
            }
        );
    }
}
