// SPDX-License-Identifier: AGPL-3.0-only
//! The descriptions of record types the UI draws its generic screens from:
//!
//! - `GET /api/v1/meta/record-types` ([`RECORD_TYPES_PATH`]): every standalone and single record
//!   type the caller has any right on, as [`RecordTypeSummary`]s ordered by name. Child record
//!   types are not listed (their rows are edited inside the parent's form). The list is small
//!   and bounded by the schema, so it is not paged: `meta.cursor` and `meta.has_more` are `null`.
//! - `GET /api/v1/meta/record-types/{name}` ([`record_type_path`]): one record type's
//!   [`RecordTypeDescription`]: its list and form views, the caller's rights and each field's
//!   access. A record type the caller has no right on, a child record type and a name no record
//!   type has are all answered alike, `404 NOT_FOUND`.
//!
//! Rights are the caller's roles' rules for the record type as a whole: what to show, not a
//! promise. Every operation is still decided on its record (user permissions can narrow it, and
//! an owner-only right holds on the caller's own records only).

use serde::{Deserialize, Serialize};

use crate::views::{FormView, ListView};

/// The path of the list of record types; one record type's description is under it, by name.
pub const RECORD_TYPES_PATH: &str = "/api/v1/meta/record-types";

/// The path of record type `name`'s description. The name is a record type's identifier (lower
/// case letters, digits and `_`), so it needs no encoding; the client checks it before sending.
pub fn record_type_path(name: &str) -> String {
    format!("{RECORD_TYPES_PATH}/{name}")
}

/// Whether a record type has many records or one per tenant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordTypeKind {
    /// Many records, listed at `/api/v1/<path>` and each read at `/api/v1/<path>/{name}`.
    Standalone,
    /// One record per tenant (settings), read and replaced at `/api/v1/<path>`; no list.
    Single,
    /// A kind this client does not know (a newer server's).
    #[serde(other)]
    Unknown,
}

/// The rights a set of rules grants, one flag per permission type. A permission type a newer
/// server adds is ignored by an older client, and one an older server does not send reads as
/// not granted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rights {
    /// See records and list them.
    pub read: bool,
    /// Change a record that exists.
    pub write: bool,
    /// Make a new record.
    pub create: bool,
    /// Delete a record.
    pub delete: bool,
    /// Submit a record (only on a submittable record type).
    pub submit: bool,
    /// Cancel a submitted record (only on a submittable record type).
    pub cancel: bool,
    /// Make an amended copy of a cancelled record (only on a submittable record type).
    pub amend: bool,
    /// See the record type's reports.
    pub report: bool,
    /// Export the records.
    pub export: bool,
}

/// One record type in the list of those the caller has any right on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordTypeSummary {
    /// The record type's identifier (`company`), which names its description.
    pub name: String,
    /// What the user sees (`Company`).
    pub label: String,
    /// The segment of its record routes after `/api/v1/` (`companies`, `tenant-settings`).
    pub path: String,
    /// Standalone or single.
    pub kind: RecordTypeKind,
    /// What the caller's roles grant on the record type.
    pub rights: Rights,
    /// The rights in `rights` that only owner rules grant: held on the caller's own records
    /// only. Records have no owner yet, so such a right allows nothing today.
    #[serde(default)]
    pub owner_only: Rights,
}

/// What the caller may do with one field of a record type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldAccess {
    /// The field, as its form field names it.
    pub field: String,
    /// The caller may see the field's value.
    pub read: bool,
    /// The caller may change the field on a stored record.
    pub write: bool,
}

/// One record type as the UI draws it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordTypeDescription {
    /// The record type's identifier.
    pub name: String,
    /// What the user sees.
    pub label: String,
    /// The segment of its record routes after `/api/v1/`.
    pub path: String,
    /// Standalone or single.
    pub kind: RecordTypeKind,
    /// What the caller's roles grant on the record type.
    pub rights: Rights,
    /// The rights in `rights` that only owner rules grant.
    #[serde(default)]
    pub owner_only: Rights,
    /// The list view; `null` for a single record type, which has no list.
    pub list_view: Option<ListView>,
    /// The form view, each table field with its grid's columns.
    pub form_view: FormView,
    /// Each top-level field of the form, in form order, with what the caller may do with it. A
    /// table field's entry covers its rows. A field without an entry follows the record's
    /// rights (`read`, and `write` unless the form marks it `read_only`).
    #[serde(default)]
    pub fields: Vec<FieldAccess>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::views::{FieldKind, FormField, FormSection, ListColumn};

    fn reader() -> Rights {
        Rights { read: true, ..Rights::default() }
    }

    #[test]
    fn a_summary_is_an_object_with_every_right_named() {
        let summary = RecordTypeSummary {
            name: "tenant_settings".to_owned(),
            label: "Tenant Settings".to_owned(),
            path: "tenant-settings".to_owned(),
            kind: RecordTypeKind::Single,
            rights: Rights { write: true, ..reader() },
            owner_only: Rights::default(),
        };
        let none = json!({
            "read": false, "write": false, "create": false, "delete": false, "submit": false,
            "cancel": false, "amend": false, "report": false, "export": false
        });
        let wire = json!({
            "name": "tenant_settings",
            "label": "Tenant Settings",
            "path": "tenant-settings",
            "kind": "single",
            "rights": {
                "read": true, "write": true, "create": false, "delete": false, "submit": false,
                "cancel": false, "amend": false, "report": false, "export": false
            },
            "owner_only": none
        });
        assert_eq!(serde_json::to_value(&summary).unwrap(), wire);
        assert_eq!(serde_json::from_value::<RecordTypeSummary>(wire).unwrap(), summary);
    }

    #[test]
    fn rights_and_kinds_from_another_server_version_still_read() {
        let older = json!({
            "name": "company", "label": "Company", "path": "companies", "kind": "standalone",
            "rights": {"read": true}
        });
        let summary = serde_json::from_value::<RecordTypeSummary>(older).unwrap();
        assert_eq!((summary.rights, summary.owner_only), (reader(), Rights::default()));
        let newer = json!({
            "name": "board", "label": "Board", "path": "boards", "kind": "tree",
            "rights": {"read": true, "print": true}, "owner_only": {}
        });
        let summary = serde_json::from_value::<RecordTypeSummary>(newer).unwrap();
        assert_eq!((summary.kind, summary.rights), (RecordTypeKind::Unknown, reader()));
    }

    #[test]
    fn a_description_reads_with_its_views_and_field_access() {
        let wire = json!({
            "name": "currency",
            "label": "Currency",
            "path": "currencies",
            "kind": "standalone",
            "rights": {"read": true},
            "list_view": {
                "record_type": "currency",
                "label": "Currency",
                "columns": [
                    {"field": "name", "label": "Name", "kind": {"type": "data", "max_length": 140}}
                ]
            },
            "form_view": {
                "record_type": "currency",
                "label": "Currency",
                "sections": [{"label": null, "fields": [
                    {"name": "minor_units", "label": "Minor Units", "kind": {"type": "int"},
                     "required": true, "read_only": false, "columns": null}
                ]}]
            },
            "fields": [{"field": "minor_units", "read": true, "write": false}]
        });
        let description = serde_json::from_value::<RecordTypeDescription>(wire).unwrap();
        let name = ListColumn {
            field: "name".to_owned(),
            label: "Name".to_owned(),
            kind: FieldKind::Data { max_length: 140 },
        };
        let minor_units = FormField {
            name: "minor_units".to_owned(),
            label: "Minor Units".to_owned(),
            kind: FieldKind::Int,
            required: true,
            read_only: false,
            columns: None,
        };
        let expected = RecordTypeDescription {
            name: "currency".to_owned(),
            label: "Currency".to_owned(),
            path: "currencies".to_owned(),
            kind: RecordTypeKind::Standalone,
            rights: reader(),
            owner_only: Rights::default(),
            list_view: Some(ListView {
                record_type: "currency".to_owned(),
                label: "Currency".to_owned(),
                columns: vec![name],
            }),
            form_view: FormView {
                record_type: "currency".to_owned(),
                label: "Currency".to_owned(),
                sections: vec![FormSection { label: None, fields: vec![minor_units] }],
            },
            fields: vec![FieldAccess {
                field: "minor_units".to_owned(),
                read: true,
                write: false,
            }],
        };
        assert_eq!(description, expected);
    }

    #[test]
    fn a_single_has_no_list_and_a_description_without_fields_reads_empty() {
        let wire = json!({
            "name": "tenant_settings", "label": "Tenant Settings", "path": "tenant-settings",
            "kind": "single", "rights": {"read": true}, "owner_only": {},
            "list_view": null,
            "form_view": {"record_type": "tenant_settings", "label": "Tenant Settings", "sections": []}
        });
        let description = serde_json::from_value::<RecordTypeDescription>(wire).unwrap();
        assert_eq!(description.list_view, None);
        assert!(description.fields.is_empty());
    }

    #[test]
    fn a_description_is_under_the_list_by_name() {
        assert_eq!(RECORD_TYPES_PATH, "/api/v1/meta/record-types");
        assert_eq!(record_type_path("company"), "/api/v1/meta/record-types/company");
    }
}
