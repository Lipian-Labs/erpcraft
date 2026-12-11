// SPDX-License-Identifier: AGPL-3.0-only
//! The `id` and `name` keys of a standalone record's body. Neither is a field: the database
//! gives the id and the naming rule the name. A body may still carry them, since a client often
//! sends back the record it read, but only with the values they will have; anything else is
//! refused, naming the key, rather than dropped.
//!
//! Also here: the name a record gets from a field naming rule, and the body of a partial update,
//! which is the stored record with the request's keys laid over it.

use erpcraft_api::{ErrorDetail, Record};
use erpcraft_meta::{NamingRule, RecordKind};
use serde_json::Value;

use super::check::{CheckedBody, detail};
use super::value::Checked;
use crate::shape::{ChildTable, Shape};

/// What the `id` and `name` of the record will be.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Identity<'a> {
    /// A record being created; its name when the naming rule gives one from the body.
    New {
        /// The name the record will get, if known before the insert.
        name: Option<&'a str>,
    },
    /// A stored record keeping `id`, named `name` after the change.
    Existing {
        /// Its id.
        id: i64,
        /// Its name after the change.
        name: &'a str,
    },
}

/// Problems with the `id` and `name` keys of `body`, for a record that will have `identity`.
pub(crate) fn check_identity(body: &Record, identity: Identity<'_>) -> Vec<ErrorDetail> {
    let mut details = Vec::new();
    if let Some(given) = body.get("id").filter(|value| !value.is_null()) {
        match identity {
            Identity::New { .. } => details.push(detail("id", "is given by the database")),
            Identity::Existing { id, .. } if given.as_i64() != Some(id) => {
                details.push(detail("id", "cannot be changed"));
            }
            Identity::Existing { .. } => {}
        }
    }
    if let Some(given) = body.get("name").filter(|value| !value.is_null()) {
        let expected = match identity {
            Identity::New { name } => name,
            Identity::Existing { name, .. } => Some(name),
        };
        if expected.is_none_or(|name| given.as_str() != Some(name)) {
            details.push(detail("name", "is given by the record type's naming rule"));
        }
    }
    details
}

/// The name a field naming rule gives the checked record: the naming field's value. `None` for
/// any other rule, or a single record type.
pub(crate) fn field_name(shape: &Shape<'_>, checked: &CheckedBody) -> Option<String> {
    let RecordKind::Standalone { naming: NamingRule::Field { field } } = &shape.record_type.kind
    else {
        return None;
    };
    let index = shape.columns.iter().position(|column| &column.field.name == field)?;
    match checked.columns.get(index) {
        Some(Checked::Text(Some(name))) => Some(name.clone()),
        _ => None,
    }
}

/// The body of a partial update: the stored record's writable fields with `patch`'s keys laid
/// over them, so a table field in `patch` replaces all its rows and an absent key keeps its
/// value. `id`, `name` and read-only fields of the stored record are left out (a body never sets
/// them), and so are the read-only fields of the rows it keeps; `patch`'s own are kept, to be
/// checked like any key.
pub(crate) fn merge(shape: &Shape<'_>, before: &Record, patch: Record) -> Record {
    let mut merged = Record::new();
    for (key, value) in before {
        if !shape.record_type.field(key).is_some_and(|field| !field.read_only) {
            continue;
        }
        let value = match shape.children.iter().find(|child| child.field.name == *key) {
            Some(child) => writable_rows(child, value),
            None => value.clone(),
        };
        merged.insert(key.clone(), value);
    }
    merged.extend(patch);
    merged
}

/// Stored rows of table field `child` without their read-only fields: what a body may carry,
/// and all a change compares.
pub(crate) fn writable_rows(child: &ChildTable<'_>, rows: &Value) -> Value {
    let Value::Array(rows) = rows else {
        return rows.clone();
    };
    let writable = |key: &String| {
        child.columns.iter().any(|column| column.field.name == *key && !column.field.read_only)
    };
    let rows = rows.iter().map(|row| match row {
        Value::Object(values) => Value::Object(
            values
                .iter()
                .filter(|(key, _)| writable(*key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        other => other.clone(),
    });
    Value::Array(rows.collect())
}

/// `true` if `value` and the stored `before` are the same value, a missing key being `null`.
pub(crate) fn same(value: &Value, before: Option<&Value>) -> bool {
    before.unwrap_or(&Value::Null) == value
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::body::check::check_body;
    use crate::shape::tests::{read_only_schema, sample_schema};

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    fn fields(details: &[ErrorDetail]) -> Vec<&str> {
        details.iter().map(|detail| detail.field.as_str()).collect()
    }

    #[test]
    fn a_new_record_takes_no_id_and_only_the_name_it_will_get() {
        let new = Identity::New { name: Some("Acme") };
        assert!(check_identity(&record(json!({"name": "Acme", "id": null})), new).is_empty());
        let wrong = record(json!({"name": "Other", "id": 3}));
        assert_eq!(fields(&check_identity(&wrong, new)), ["id", "name"]);
        let unnamed = Identity::New { name: None };
        assert_eq!(fields(&check_identity(&record(json!({"name": "x"})), unnamed)), ["name"]);
    }

    #[test]
    fn a_stored_record_keeps_its_id_and_takes_its_new_name() {
        let existing = Identity::Existing { id: 7, name: "Acme" };
        assert!(check_identity(&record(json!({"id": 7, "name": "Acme"})), existing).is_empty());
        let moved = record(json!({"id": 8, "name": "Acme Ltd"}));
        assert_eq!(fields(&check_identity(&moved, existing)), ["id", "name"]);
    }

    #[test]
    fn a_field_naming_rule_names_the_record_by_the_field() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "party").unwrap();
        let checked = check_body(&shape, &record(json!({"party_name": "Acme"}))).unwrap();
        assert_eq!(field_name(&shape, &checked).as_deref(), Some("Acme"));
        let custom = Shape::of(&schema, "order").unwrap();
        let checked = check_body(&custom, &record(json!({"code": "A", "party": "x"}))).unwrap();
        assert_eq!(field_name(&custom, &checked), None);
    }

    #[test]
    fn a_patch_lays_its_keys_over_the_stored_writable_fields() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let before = record(json!({
            "id": 1, "name": "O-1", "code": "A", "party": "Acme", "seen": 4,
            "lines": [{"party": null, "qty": 1}]
        }));
        let merged = merge(&shape, &before, record(json!({"code": "B", "lines": []})));
        assert_eq!(merged, record(json!({"code": "B", "party": "Acme", "lines": []})));
    }

    #[test]
    fn kept_rows_lose_their_read_only_fields_so_a_patch_of_the_parent_passes() {
        let schema = read_only_schema();
        let shape = Shape::of(&schema, "job").unwrap();
        let before = record(json!({
            "id": 1, "name": "j", "code": "A",
            "lines": [{"qty": 1, "checked_by": 9}], "history": [{"note": "made"}]
        }));
        let merged = merge(&shape, &before, record(json!({"code": "B"})));
        assert_eq!(merged, record(json!({"code": "B", "lines": [{"qty": 1}]})));
        assert!(check_body(&shape, &merged).is_ok());
        // A read-only field the request itself sends is still refused.
        let sent = record(json!({"lines": [{"qty": 1, "checked_by": 2}]}));
        let details = check_body(&shape, &merge(&shape, &before, sent)).unwrap_err();
        assert_eq!(fields(&details), ["lines[0].checked_by"]);
    }
}
