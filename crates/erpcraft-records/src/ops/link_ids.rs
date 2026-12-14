// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a change moves a link, decided by ids (#77). A link is stored as its target's id and
//! shown as its name, and a name says which record only at the moment it was looked up: a record
//! renamed and its old name given to another in between leaves the name equal and the id
//! different. So a change compares the id it resolved with the id the stored record carries in
//! its `_links`, in the record and in each row, never the two names.

use erpcraft_api::{LINKS_KEY, Record};
use serde_json::Value;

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

/// Whether any writable link of the resolved `rows` of table field `child` differs from the
/// link the stored row at the same place holds. Rows that differ in number are left to the
/// comparison of their values.
pub(crate) fn row_links_moved(
    child: &ChildTable<'_>,
    rows: &[Vec<SqlValue>],
    stored: &Value,
) -> bool {
    let Value::Array(stored) = stored else { return false };
    rows.iter().zip(stored).any(|(row, before)| {
        let Value::Object(before) = before else { return false };
        child.columns.iter().zip(row).any(|(column, bound)| {
            !column.field.read_only && link_moved(column, bound, before) == Some(true)
        })
    })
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
