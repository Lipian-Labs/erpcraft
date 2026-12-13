// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-meta`'s list and form views turned into `erpcraft-api`'s copies of them, which the
//! client reads without the record-type engine. Every match is exhaustive, so a field type added
//! to `erpcraft-meta` does not build until it has its wire form; the test checks both write the
//! same JSON for every platform record type.

use erpcraft_api as api;
use erpcraft_meta as meta;

/// A list view on the wire.
pub(crate) fn wire_list_view(view: meta::ListView) -> api::ListView {
    api::ListView {
        record_type: view.record_type,
        label: view.label,
        columns: view.columns.into_iter().map(wire_column).collect(),
    }
}

/// A form view on the wire, each table field with its grid's columns.
pub(crate) fn wire_form_view(view: meta::FormView) -> api::FormView {
    let sections = view
        .sections
        .into_iter()
        .map(|section| api::FormSection {
            label: section.label,
            fields: section.fields.into_iter().map(wire_field).collect(),
        })
        .collect();
    api::FormView { record_type: view.record_type, label: view.label, sections }
}

fn wire_column(column: meta::ListColumn) -> api::ListColumn {
    api::ListColumn { field: column.field, label: column.label, kind: wire_kind(column.kind) }
}

fn wire_field(field: meta::FormField) -> api::FormField {
    api::FormField {
        name: field.name,
        label: field.label,
        kind: wire_kind(field.kind),
        required: field.required,
        read_only: field.read_only,
        columns: field.columns.map(|columns| columns.into_iter().map(wire_field).collect()),
    }
}

fn wire_kind(kind: meta::FieldKind) -> api::FieldKind {
    use meta::FieldKind as Meta;
    match kind {
        Meta::Data { max_length } => api::FieldKind::Data { max_length },
        Meta::Text => api::FieldKind::Text,
        Meta::Link { target } => api::FieldKind::Link { target },
        Meta::Int => api::FieldKind::Int,
        Meta::Currency { currency_field } => api::FieldKind::Currency { currency_field },
        Meta::Date => api::FieldKind::Date,
        Meta::Check { default } => api::FieldKind::Check { default },
        Meta::Select { options } => api::FieldKind::Select { options },
        Meta::Table { child } => api::FieldKind::Table { child },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_views_write_the_json_erpcraft_meta_writes_for_every_platform_record_type() {
        let schema = erpcraft_core::platform_schema().unwrap();
        let mut forms = 0;
        let mut lists = 0;
        for record_type in schema.record_types().iter().filter(|found| !found.is_child()) {
            let form = meta::form_view(&schema, &record_type.name).unwrap();
            let engine = serde_json::to_value(&form).unwrap();
            assert_eq!(serde_json::to_value(wire_form_view(form)).unwrap(), engine);
            forms += 1;
            if record_type.is_single() {
                continue;
            }
            let list = meta::list_view(&schema, &record_type.name).unwrap();
            let engine = serde_json::to_value(&list).unwrap();
            assert_eq!(serde_json::to_value(wire_list_view(list)).unwrap(), engine);
            lists += 1;
        }
        // Nine record types that are not children, one of them single (Tenant Settings).
        assert_eq!((forms, lists), (9, 8));
    }
}
