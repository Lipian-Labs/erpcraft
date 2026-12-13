// SPDX-License-Identifier: AGPL-3.0-only
//! The list and form views of a record type as the description route sends them
//! (`GET /api/v1/meta/record-types/{name}`, [`crate::RecordTypeDescription`]): the same JSON
//! `erpcraft-meta`'s `list_view` and `form_view` write, read back here so the client needs no
//! record-type engine. A field type this crate does not know yet reads as
//! [`FieldKind::Unknown`], so a newer server's field types do not break an older client.

use serde::{Deserialize, Serialize};

/// What a field holds, so the UI picks the widget and formats the value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FieldKind {
    /// A short line of text, at most `max_length` characters.
    Data {
        /// Largest number of characters.
        max_length: u16,
    },
    /// Free text of any length.
    Text,
    /// A record of another (or the same) record type, shown and given by its name.
    Link {
        /// The record type linked to, by name.
        target: String,
    },
    /// A whole number.
    Int,
    /// An amount of money, a decimal string on the wire; its currency is the value of a link
    /// field of the same record.
    Currency {
        /// The link field holding the currency.
        currency_field: String,
    },
    /// A calendar date without a time zone (ISO 8601).
    Date,
    /// Yes or no; never empty.
    Check {
        /// The value for a new record.
        default: bool,
    },
    /// One of a fixed list of values.
    Select {
        /// The allowed values, in display order.
        options: Vec<String>,
    },
    /// Rows of a child record type, shown as a grid.
    Table {
        /// The child record type, by name.
        child: String,
    },
    /// A field type this client does not know (a newer server's); show it read-only as text.
    #[serde(other)]
    Unknown,
}

/// A column of a list view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListColumn {
    /// The field shown (`name` for the record's name). A link column holds the linked record's
    /// name.
    pub field: String,
    /// The column heading.
    pub label: String,
    /// The field's type.
    pub kind: FieldKind,
}

/// The list of records of one record type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListView {
    /// The record type, by name.
    pub record_type: String,
    /// The list's title.
    pub label: String,
    /// The columns: the record's name, then every field marked for the list, in form order.
    pub columns: Vec<ListColumn>,
}

/// One input on a form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormField {
    /// The field.
    pub name: String,
    /// Its label.
    pub label: String,
    /// Its type.
    pub kind: FieldKind,
    /// A value must be given.
    #[serde(default)]
    pub required: bool,
    /// Set by ERPCraft, never by a user: shown but not editable, whatever the user's rights.
    #[serde(default)]
    pub read_only: bool,
    /// For a table field, the grid's columns (the child record type's fields); otherwise `null`.
    #[serde(default)]
    pub columns: Option<Vec<FormField>>,
}

/// A titled group of inputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormSection {
    /// The heading, if any.
    pub label: Option<String>,
    /// The inputs, in order.
    pub fields: Vec<FormField>,
}

/// The form for one record of a record type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormView {
    /// The record type, by name.
    pub record_type: String,
    /// The form's title.
    pub label: String,
    /// The sections, in order.
    pub sections: Vec<FormSection>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_field_kind_reads_from_its_tagged_object() {
        let table = [
            (json!({"type": "data", "max_length": 140}), FieldKind::Data { max_length: 140 }),
            (json!({"type": "text"}), FieldKind::Text),
            (
                json!({"type": "link", "target": "country"}),
                FieldKind::Link { target: "country".to_owned() },
            ),
            (json!({"type": "int"}), FieldKind::Int),
            (
                json!({"type": "currency", "currency_field": "currency"}),
                FieldKind::Currency { currency_field: "currency".to_owned() },
            ),
            (json!({"type": "date"}), FieldKind::Date),
            (json!({"type": "check", "default": true}), FieldKind::Check { default: true }),
            (
                json!({"type": "select", "options": ["A", "B"]}),
                FieldKind::Select { options: vec!["A".to_owned(), "B".to_owned()] },
            ),
            (
                json!({"type": "table", "child": "has_role"}),
                FieldKind::Table { child: "has_role".to_owned() },
            ),
        ];
        for (wire, kind) in table {
            assert_eq!(serde_json::from_value::<FieldKind>(wire.clone()).unwrap(), kind);
            assert_eq!(serde_json::to_value(&kind).unwrap(), wire);
        }
    }

    #[test]
    fn a_field_kind_a_newer_server_added_reads_as_unknown() {
        let newer = json!({"type": "geolocation", "precision": 6});
        assert_eq!(serde_json::from_value::<FieldKind>(newer).unwrap(), FieldKind::Unknown);
    }

    #[test]
    fn a_form_reads_with_a_grid_and_without_its_optional_flags() {
        let wire = json!({
            "record_type": "user",
            "label": "User",
            "sections": [
                {"label": null, "fields": [
                    {"name": "email", "label": "Email", "kind": {"type": "data", "max_length": 140},
                     "required": true, "read_only": false, "columns": null}
                ]},
                {"label": "Roles", "fields": [
                    {"name": "roles", "label": "Roles",
                     "kind": {"type": "table", "child": "has_role"},
                     "columns": [
                        {"name": "role", "label": "Role",
                         "kind": {"type": "link", "target": "role"}}
                     ]}
                ]}
            ]
        });
        let form = serde_json::from_value::<FormView>(wire).unwrap();
        let email = FormField {
            name: "email".to_owned(),
            label: "Email".to_owned(),
            kind: FieldKind::Data { max_length: 140 },
            required: true,
            read_only: false,
            columns: None,
        };
        let role = FormField {
            name: "role".to_owned(),
            label: "Role".to_owned(),
            kind: FieldKind::Link { target: "role".to_owned() },
            required: false,
            read_only: false,
            columns: None,
        };
        let roles = FormField {
            name: "roles".to_owned(),
            label: "Roles".to_owned(),
            kind: FieldKind::Table { child: "has_role".to_owned() },
            required: false,
            read_only: false,
            columns: Some(vec![role]),
        };
        let expected = FormView {
            record_type: "user".to_owned(),
            label: "User".to_owned(),
            sections: vec![
                FormSection { label: None, fields: vec![email] },
                FormSection { label: Some("Roles".to_owned()), fields: vec![roles] },
            ],
        };
        assert_eq!(form, expected);
    }

    #[test]
    fn a_list_view_is_its_columns_in_order() {
        let view = ListView {
            record_type: "currency".to_owned(),
            label: "Currency".to_owned(),
            columns: vec![ListColumn {
                field: "name".to_owned(),
                label: "Name".to_owned(),
                kind: FieldKind::Data { max_length: 140 },
            }],
        };
        let wire = json!({
            "record_type": "currency",
            "label": "Currency",
            "columns": [
                {"field": "name", "label": "Name", "kind": {"type": "data", "max_length": 140}}
            ]
        });
        assert_eq!(serde_json::to_value(&view).unwrap(), wire);
        assert_eq!(serde_json::from_value::<ListView>(wire).unwrap(), view);
    }
}
