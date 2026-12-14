// SPDX-License-Identifier: AGPL-3.0-only
//! A whole body checked against its record type: every key must be a writable field (`id` and
//! `name` are left to [`super::identity`], `_links` to [`super::links`]), every value fit its
//! field, and table fields hold arrays of row objects, each checked against the child record
//! type. Every problem is reported at once, each naming its field; nothing is dropped silently.

use erpcraft_api::{ErrorDetail, LINKS_KEY, Record};
use serde_json::Value;

use super::links::{prefer_id, sent_links};
use super::value::{Checked, check_value, empty};
use crate::shape::{ChildTable, Column, Shape};

/// The most rows one table field may hold in a body.
pub(crate) const MAX_ROWS: usize = 1_000;

/// The keys a standalone record carries besides its fields.
pub(crate) const IDENTITY_KEYS: [&str; 2] = ["id", "name"];

/// A body whose values all fit their fields, in the order of the shape's columns and children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckedBody {
    /// One value per column of the shape (read-only columns empty: a body never sets them); a
    /// link the body's `_links` names by id is [`Checked::LinkById`].
    pub(crate) columns: Vec<Checked>,
    /// Per table field of the shape, its rows, each with one value per child column.
    pub(crate) children: Vec<Vec<Vec<Checked>>>,
}

/// Checks `body` against `shape`.
///
/// # Errors
/// Every problem found, each naming its field.
pub(crate) fn check_body(
    shape: &Shape<'_>,
    body: &Record,
) -> Result<CheckedBody, Vec<ErrorDetail>> {
    let mut details = Vec::new();
    for key in body.keys() {
        let is_identity = !shape.is_single() && IDENTITY_KEYS.contains(&key.as_str());
        if !is_identity && key != LINKS_KEY {
            let read_only = shape.record_type.field(key).map(|field| field.read_only);
            key_problem(read_only, key, &mut details);
        }
    }
    let columns = check_columns(&shape.columns, body, "", &mut details);
    let children = shape
        .children
        .iter()
        .map(|child| {
            // A read-only table field is never written: its key is refused above, and its rows
            // are left as stored (no rows here means "not given", never "delete them").
            if child.field.read_only {
                return Vec::new();
            }
            check_rows(child, body.get(&child.field.name), &mut details)
        })
        .collect();
    if details.is_empty() { Ok(CheckedBody { columns, children }) } else { Err(details) }
}

/// Rows of table field `child` as they travel, the same as a stored record gives them back:
/// one object per row, each with every field of the child record type.
pub(crate) fn rows_json(child: &ChildTable<'_>, rows: &[Vec<Checked>]) -> Value {
    let objects = rows.iter().map(|row| {
        let pairs = child.columns.iter().zip(row);
        Value::Object(
            pairs.map(|(column, value)| (column.field.name.clone(), value.to_json())).collect(),
        )
    });
    Value::Array(objects.collect())
}

/// The problem with a key of a body, if any: `read_only` is `None` for a key that names no
/// field, else whether the field is read-only.
fn key_problem(read_only: Option<bool>, key: &str, details: &mut Vec<ErrorDetail>) {
    match read_only {
        None => details.push(detail(key, "is not a field of this record type")),
        Some(true) => details.push(detail(key, "is read-only")),
        Some(false) => {}
    }
}

/// The values of `columns` in `values`, each link named by id where `values`' `_links` says so;
/// a field at fault is reported as `prefix` + its name.
fn check_columns(
    columns: &[Column<'_>],
    values: &Record,
    prefix: &str,
    details: &mut Vec<ErrorDetail>,
) -> Vec<Checked> {
    let sent = sent_links(columns, (values, prefix), details);
    columns
        .iter()
        .map(|column| {
            if column.field.read_only {
                return empty(column);
            }
            match check_value(column, values.get(&column.field.name)) {
                Ok(checked) => prefer_id(checked, sent.get(&column.field.name)),
                Err(issue) => {
                    details.push(detail(&format!("{prefix}{}", column.field.name), &issue));
                    empty(column)
                }
            }
        })
        .collect()
}

/// The rows of table field `child`: none for an absent key or `null`.
fn check_rows(
    child: &ChildTable<'_>,
    value: Option<&Value>,
    details: &mut Vec<ErrorDetail>,
) -> Vec<Vec<Checked>> {
    let table = child.field.name.as_str();
    let rows = match value {
        None | Some(Value::Null) => return Vec::new(),
        Some(Value::Array(rows)) => rows,
        Some(_) => {
            details.push(detail(table, "must be an array of rows"));
            return Vec::new();
        }
    };
    if rows.len() > MAX_ROWS {
        details.push(detail(table, &format!("holds more than {MAX_ROWS} rows")));
        return Vec::new();
    }
    rows.iter().enumerate().map(|(index, row)| check_row(child, (index, row), details)).collect()
}

/// Row `index` (counted from 0, as in the body's array) of table field `child`.
fn check_row(
    child: &ChildTable<'_>,
    (index, row): (usize, &Value),
    details: &mut Vec<ErrorDetail>,
) -> Vec<Checked> {
    let prefix = format!("{}[{index}]", child.field.name);
    let Value::Object(values) = row else {
        details.push(detail(&prefix, "must be an object"));
        return child.columns.iter().map(empty).collect();
    };
    for key in values.keys().filter(|key| *key != LINKS_KEY) {
        let column = child.columns.iter().find(|column| &column.field.name == key);
        let read_only = column.map(|column| column.field.read_only);
        key_problem(read_only, &format!("{prefix}.{key}"), details);
    }
    check_columns(&child.columns, values, &format!("{prefix}."), details)
}

/// A detail naming `field`.
pub(crate) fn detail(field: &str, issue: &str) -> ErrorDetail {
    ErrorDetail { field: field.to_owned(), issue: issue.to_owned() }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shape::tests::sample_schema;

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
    fn a_good_body_gives_one_value_per_column_and_its_rows() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let body = record(json!({
            "id": 4, "name": "x", "code": "A1", "party": "Acme", "total": "1050",
            "lines": [{"party": "Acme", "qty": 2}, {"qty": 3}]
        }));
        let checked = check_body(&shape, &body).unwrap();
        assert_eq!(checked.columns.len(), shape.columns.len());
        assert_eq!(checked.columns.get(3), Some(&Checked::Money(Some(1050))));
        let rows = checked.children.first().unwrap();
        assert_eq!(rows.len(), 2);
        let child = shape.children.first().unwrap();
        assert_eq!(
            rows_json(child, rows),
            json!([{"party": "Acme", "qty": 2}, {"party": null, "qty": 3}])
        );
    }

    #[test]
    fn every_problem_is_named_at_once() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let body = record(json!({
            "party": "Acme", "colour": "red", "seen": 1, "paid": "yes",
            "lines": [{"qty": "two", "extra": 1}, 7]
        }));
        let details = check_body(&shape, &body).unwrap_err();
        let mut named = fields(&details);
        named.sort_unstable();
        assert_eq!(
            named,
            ["code", "colour", "lines[0].extra", "lines[0].qty", "lines[1]", "paid", "seen"]
        );
    }

    #[test]
    fn a_table_field_must_hold_an_array_of_at_most_the_largest_count() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let base = json!({"code": "A1", "party": "Acme"});
        let mut body = record(base.clone());
        body.insert("lines".into(), json!({"qty": 1}));
        assert_eq!(fields(&check_body(&shape, &body).unwrap_err()), ["lines"]);
        let mut body = record(base);
        body.insert("lines".into(), Value::Array(vec![json!({"qty": 1}); MAX_ROWS + 1]));
        assert_eq!(fields(&check_body(&shape, &body).unwrap_err()), ["lines"]);
    }

    #[test]
    fn a_company_abbreviation_takes_ten_characters_and_refuses_eleven() {
        let schema = erpcraft_core::platform_schema().unwrap();
        let shape = Shape::of(&schema, "company").unwrap();
        let company = |abbr: &str| {
            record(json!({
                "company_name": "Acme", "abbr": abbr, "country": "US", "default_currency": "USD"
            }))
        };
        // Ten characters, the most a numbering series takes from an abbreviation (#45).
        assert!(check_body(&shape, &company("ABCDEFGHIJ")).is_ok());
        let details = check_body(&shape, &company("ABCDEFGHIJK")).unwrap_err();
        assert_eq!(details, [detail("abbr", "is longer than 10 characters")]);
    }

    #[test]
    fn links_sent_with_their_ids_are_named_by_id_in_the_record_and_its_rows() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let body = record(json!({
            "code": "A1", "party": "Acme", "_links": {"party": {"id": 4, "name": "Acme"}},
            "lines": [{"party": "Acme", "qty": 2, "_links": {"party": {"id": 4, "name": "Acme"}}}]
        }));
        let checked = check_body(&shape, &body).unwrap();
        let by_id = Checked::LinkById { id: 4, name: "Acme".to_owned() };
        assert_eq!(checked.columns.get(1), Some(&by_id));
        let row = checked.children.first().and_then(|rows| rows.first()).unwrap();
        assert_eq!(row.first(), Some(&by_id));
    }

    #[test]
    fn a_bad_links_entry_in_a_row_is_named_with_the_row() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let body = record(json!({
            "code": "A1", "party": "Acme",
            "lines": [{"qty": 2, "_links": {"qty": {"id": 1}}}]
        }));
        assert_eq!(fields(&check_body(&shape, &body).unwrap_err()), ["lines[0]._links.qty"]);
    }

    #[test]
    fn a_single_record_has_no_id_or_name() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "settings").unwrap();
        let body = record(json!({"id": 1, "home": "Acme"}));
        assert_eq!(fields(&check_body(&shape, &body).unwrap_err()), ["id"]);
    }
}
