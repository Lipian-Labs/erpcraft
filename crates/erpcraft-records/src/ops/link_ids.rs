// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a change moves a link, decided by ids (#77). A link is stored as its target's id and
//! shown as its name, and a name says which record only at the moment it was looked up: a record
//! renamed and its old name given to another in between leaves the name equal and the id
//! different. So a change compares the id it resolved with the id the stored record carries in
//! its `_links`, in the record and in each row, never the two names.

use erpcraft_api::{LINKS_KEY, Record};
use serde_json::Value;

use crate::body::same;
use crate::shape::{ChildTable, Column, ColumnKind};
use crate::sql::SqlValue;

/// The key of the linked record's id in an entry of `_links`.
const ID: &str = "id";

/// Whether link `column`, resolved to `bound`, differs from the link `stored` (a record or a
/// row, as read) holds. `None` when the column is no link or `stored` carries no `_links`, so
/// the caller compares the values as it does any other field's.
pub(crate) fn link_moved(column: &Column<'_>, bound: &SqlValue, stored: &Record) -> Option<bool> {
    let (ColumnKind::Link(_), SqlValue::Int(id)) = (&column.kind, bound) else {
        return None;
    };
    let links = stored.get(LINKS_KEY)?.as_object()?;
    let before = links.get(&column.field.name).and_then(|entry| entry.get(ID)?.as_i64());
    Some(*id != before)
}

/// Whether the rows a body gives for table field `child` (`sent`, as JSON, and `bound`, the
/// same rows ready to bind) differ from the `stored` ones in their writable fields: a link by
/// the id it resolved to, so a linked record's new name alone rewrites nothing and another
/// record under the same name does, and every other field by its value. A row's read-only
/// fields are not compared: a body never sets them.
pub(crate) fn rows_changed(
    child: &ChildTable<'_>,
    (sent, bound): (&Value, &[Vec<SqlValue>]),
    stored: &Value,
) -> bool {
    let (Value::Array(sent), Value::Array(stored)) = (sent, stored) else {
        return sent != stored;
    };
    if sent.len() != stored.len() {
        return true;
    }
    sent.iter().zip(stored).enumerate().any(|(index, (row, before))| {
        let (Value::Object(row), Value::Object(before)) = (row, before) else {
            return row != before;
        };
        row_changed(child, (row, bound.get(index)), before)
    })
}

/// Whether one row differs from the stored row `before` in a writable field.
fn row_changed(
    child: &ChildTable<'_>,
    (row, bound): (&Record, Option<&Vec<SqlValue>>),
    before: &Record,
) -> bool {
    let writable = child.columns.iter().enumerate().filter(|(_, column)| !column.field.read_only);
    for (position, column) in writable {
        let name = column.field.name.as_str();
        let moved = bound
            .and_then(|values| values.get(position))
            .and_then(|value| link_moved(column, value, before));
        let sent = row.get(name).unwrap_or(&Value::Null);
        if moved.unwrap_or_else(|| !same(sent, before.get(name))) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shape::Shape;
    use crate::shape::tests::sample_schema;

    fn record(value: Value) -> Record {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_link_to_another_id_under_the_same_name_has_moved() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let link = shape.columns.iter().find(|column| matches!(column.kind, ColumnKind::Link(_)));
        let link = link.expect("the sample order has a link field");
        let name = link.field.name.as_str();
        let stored = record(json!({name: "Acme", "_links": {name: {"id": 1, "name": "Acme"}}}));
        assert_eq!(link_moved(link, &SqlValue::Int(Some(2)), &stored), Some(true));
        assert_eq!(link_moved(link, &SqlValue::Int(Some(1)), &stored), Some(false));
        assert_eq!(link_moved(link, &SqlValue::Int(None), &stored), Some(true));
    }

    #[test]
    fn a_row_whose_link_only_shows_a_new_name_has_not_changed() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let child = shape.children.first().expect("the sample order has rows");
        let stored =
            json!([{"party": "Acme", "qty": 1, "_links": {"party": {"id": 1, "name": "Acme"}}}]);
        let bound = |id: i64| vec![vec![SqlValue::Int(Some(id)), SqlValue::Int(Some(1))]];
        // Party 1 was renamed: the body shows its new name, the id is the stored one.
        let renamed = json!([{"party": "Acme Ltd", "qty": 1}]);
        assert!(!rows_changed(child, (&renamed, &bound(1)), &stored));
        // Another party took the name: the name is the stored one, the id is not.
        let same_name = json!([{"party": "Acme", "qty": 1}]);
        assert!(rows_changed(child, (&same_name, &bound(2)), &stored));
        let other_qty = json!([{"party": "Acme", "qty": 2}]);
        assert!(rows_changed(child, (&other_qty, &bound(1)), &stored));
        let one_more = json!([{"party": "Acme", "qty": 1}, {"party": "Acme", "qty": 1}]);
        assert!(rows_changed(child, (&one_more, &bound(1)), &stored));
    }

    #[test]
    fn an_empty_stored_link_moves_only_when_one_is_given() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let link = shape.columns.iter().find(|column| matches!(column.kind, ColumnKind::Link(_)));
        let link = link.expect("the sample order has a link field");
        let name = link.field.name.as_str();
        let stored = record(json!({name: null, "_links": {name: null}}));
        assert_eq!(link_moved(link, &SqlValue::Int(None), &stored), Some(false));
        assert_eq!(link_moved(link, &SqlValue::Int(Some(3)), &stored), Some(true));
    }

    #[test]
    fn a_stored_record_without_link_ids_leaves_the_comparison_to_the_values() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let link = shape.columns.iter().find(|column| matches!(column.kind, ColumnKind::Link(_)));
        let link = link.expect("the sample order has a link field");
        let stored = record(json!({link.field.name.as_str(): "Acme"}));
        assert_eq!(link_moved(link, &SqlValue::Int(Some(2)), &stored), None);
    }
}
