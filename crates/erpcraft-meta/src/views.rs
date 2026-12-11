// SPDX-License-Identifier: AGPL-3.0-only
//! Generic list and form view descriptions, serialisable to JSON for the desktop UI.

use serde::Serialize;

use crate::definition::{DEFAULT_DATA_LENGTH, Field, FieldKind, RecordType};
use crate::error::MetaError;
use crate::schema::Schema;

/// Label of the record-name column every list starts with. ERPNext calls it "ID"; in ERPCraft the id
/// is the numeric key the user never sees, and the name is what they read and rename.
const NAME_COLUMN_LABEL: &str = "Name";

/// A column of a list view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListColumn {
    /// The field shown (`name` for the record's name). A link column holds the linked record's
    /// name: the server turns stored ids into names before the UI sees them.
    pub field: String,
    /// The column heading.
    pub label: String,
    /// The field's type, so the UI can format the cell (money by its currency, dates by locale).
    pub kind: FieldKind,
}

/// A list of records of one record type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListView {
    /// The record type.
    pub record_type: String,
    /// The list's title.
    pub label: String,
    /// The columns: the record's name, then every field marked for the list, in form order.
    pub columns: Vec<ListColumn>,
}

/// One input on a form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FormField {
    /// The field.
    pub name: String,
    /// Its label.
    pub label: String,
    /// Its type: the UI picks the widget from it.
    pub kind: FieldKind,
    /// A value must be given.
    pub required: bool,
    /// Shown but not editable.
    pub read_only: bool,
    /// For a table field, the grid's columns (the child record type's fields); otherwise `null`.
    pub columns: Option<Vec<FormField>>,
}

/// A titled group of inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FormSection {
    /// The heading, if any.
    pub label: Option<String>,
    /// The inputs, in order.
    pub fields: Vec<FormField>,
}

/// The form for one record of a record type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FormView {
    /// The record type.
    pub record_type: String,
    /// The form's title.
    pub label: String,
    /// The sections, in order.
    pub sections: Vec<FormSection>,
}

/// The list view of record type `name`.
///
/// # Errors
/// [`MetaError::UnknownRecordType`] if the schema has no record type called `name`,
/// [`MetaError::ChildHasNoListView`] for a child record type and
/// [`MetaError::SingleHasNoListView`] for a single one.
pub fn list_view(schema: &Schema, name: &str) -> Result<ListView, MetaError> {
    let record_type = schema.require(name)?;
    if record_type.is_child() {
        return Err(MetaError::ChildHasNoListView(record_type.name.clone()));
    }
    if record_type.is_single() {
        return Err(MetaError::SingleHasNoListView(record_type.name.clone()));
    }
    let name_column = ListColumn {
        field: "name".to_owned(),
        label: NAME_COLUMN_LABEL.to_owned(),
        kind: FieldKind::Data { max_length: DEFAULT_DATA_LENGTH },
    };
    let field_columns =
        record_type.fields().filter(|field| field.in_list_view).map(|field| ListColumn {
            field: field.name.clone(),
            label: field.label.clone(),
            kind: field.kind.clone(),
        });
    Ok(ListView {
        record_type: record_type.name.clone(),
        label: record_type.label.clone(),
        columns: std::iter::once(name_column).chain(field_columns).collect(),
    })
}

/// The form view of record type `name`, with each table field's grid columns filled in.
///
/// # Errors
/// [`MetaError::UnknownRecordType`] if the schema has no record type called `name` (or, for a
/// schema not built by [`Schema::new`], no child record type for a table field).
pub fn form_view(schema: &Schema, name: &str) -> Result<FormView, MetaError> {
    let record_type = schema.require(name)?;
    let sections = record_type
        .sections
        .iter()
        .map(|section| {
            let fields = section
                .fields
                .iter()
                .map(|field| form_field(schema, field))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(FormSection { label: section.label.clone(), fields })
        })
        .collect::<Result<Vec<_>, MetaError>>()?;
    Ok(FormView {
        record_type: record_type.name.clone(),
        label: record_type.label.clone(),
        sections,
    })
}

fn form_field(schema: &Schema, field: &Field) -> Result<FormField, MetaError> {
    let columns = match &field.kind {
        FieldKind::Table { child } => Some(child_columns(schema.require(child)?)),
        _ => None,
    };
    Ok(FormField {
        name: field.name.clone(),
        label: field.label.clone(),
        kind: field.kind.clone(),
        required: field.required,
        read_only: field.read_only,
        columns,
    })
}

fn child_columns(child: &RecordType) -> Vec<FormField> {
    child
        .fields()
        .map(|field| FormField {
            name: field.name.clone(),
            label: field.label.clone(),
            kind: field.kind.clone(),
            required: field.required,
            read_only: field.read_only,
            columns: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::NamingRule;

    fn schema() -> Schema {
        let row = RecordType::child("row", "Row")
            .section(None, vec![Field::int("qty", "Qty").required()]);
        let thing = RecordType::standalone("thing", "Thing", NamingRule::Custom)
            .section(
                None,
                vec![Field::int("count", "Count").in_list_view(), Field::text("notes", "Notes")],
            )
            .section(Some("Rows"), vec![Field::table("rows", "Rows", "row")]);
        Schema::new(vec![row, thing]).unwrap()
    }

    #[test]
    fn list_starts_with_name_then_list_fields() {
        let view = list_view(&schema(), "thing").unwrap();
        let fields: Vec<&str> = view.columns.iter().map(|column| column.field.as_str()).collect();
        assert_eq!(fields, ["name", "count"]);
    }

    #[test]
    fn name_column_is_labelled_name_not_id() {
        let view = list_view(&schema(), "thing").unwrap();
        let first = view.columns.first().unwrap();
        assert_eq!((first.field.as_str(), first.label.as_str()), ("name", "Name"));
    }

    #[test]
    fn form_keeps_sections_and_fills_grid_columns() {
        let view = form_view(&schema(), "thing").unwrap();
        let labels: Vec<Option<&str>> = view.sections.iter().map(|s| s.label.as_deref()).collect();
        assert_eq!(labels, [None, Some("Rows")]);
        let rows = view.sections.get(1).and_then(|s| s.fields.first()).unwrap();
        let grid = rows.columns.as_ref().unwrap();
        assert_eq!(grid.len(), 1);
        assert!(grid.first().is_some_and(|column| column.name == "qty" && column.required));
    }

    #[test]
    fn unknown_record_type_is_an_error() {
        assert_eq!(list_view(&schema(), "nope"), Err(MetaError::UnknownRecordType("nope".into())));
    }

    #[test]
    fn a_child_record_type_has_no_list_view() {
        let schema = schema();
        let child = schema
            .record_types()
            .iter()
            .find(|record_type| record_type.is_child())
            .expect("the test schema has a child record type");
        assert_eq!(
            list_view(&schema, &child.name),
            Err(MetaError::ChildHasNoListView(child.name.clone()))
        );
    }

    #[test]
    fn form_serialises_absent_grid_as_null() {
        let json = serde_json::to_value(form_view(&schema(), "thing").unwrap()).unwrap();
        assert_eq!(json["sections"][0]["fields"][0]["columns"], serde_json::Value::Null);
        assert_eq!(json["sections"][0]["fields"][0]["kind"], serde_json::json!({"type": "int"}));
    }
}
