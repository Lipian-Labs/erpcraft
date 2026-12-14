// SPDX-License-Identifier: AGPL-3.0-only
//! Rows read by the queries of `select` turned into records as they travel: every column
//! present, an empty one as `null`, in the types the `select` expressions give (text for data,
//! select, money, dates and links; `bigint` for ints; `boolean` for checks). A record or row
//! with link fields also gets `_links` (`erpcraft_api::LINKS_KEY`): per link field, the
//! target's id and the name shown, `{"id": 4, "name": "Acme"}`, or `null` for an empty link.

use erpcraft_api::{LINKS_KEY, Record};
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;

use crate::shape::{Column, ColumnKind};

/// The value of `column`, read from position `index` of `row`.
fn column_value(row: &PgRow, index: usize, column: &Column<'_>) -> Result<Value, sqlx::Error> {
    let value = match column.kind {
        ColumnKind::Int => row.try_get::<Option<i64>, _>(index)?.map(Value::from),
        ColumnKind::Bool => row.try_get::<Option<bool>, _>(index)?.map(Value::Bool),
        ColumnKind::Text | ColumnKind::Money | ColumnKind::Date | ColumnKind::Link(_) => {
            row.try_get::<Option<String>, _>(index)?.map(Value::String)
        }
    };
    Ok(value.unwrap_or(Value::Null))
}

/// How many items of a row `columns` take, starting where they start: one per column, then one
/// per link column for its id (`select`'s `column_items`).
pub(crate) fn columns_width(columns: &[Column<'_>]) -> usize {
    columns.len().saturating_add(link_columns(columns).count())
}

/// Adds `columns`, read from `row` starting at position `first`, to `record` under their field
/// names, and then, when some are links, `_links` from the link ids after them.
///
/// # Errors
/// [`sqlx::Error`] if a column does not hold the type its field reads as.
pub(crate) fn read_columns(
    row: &PgRow,
    (columns, first): (&[Column<'_>], usize),
    record: &mut Record,
) -> Result<(), sqlx::Error> {
    for (index, column) in (first..).zip(columns) {
        record.insert(column.field.name.clone(), column_value(row, index, column)?);
    }
    let mut links = Record::new();
    let ids_from = first.saturating_add(columns.len());
    for (index, column) in (ids_from..).zip(link_columns(columns)) {
        let id = row.try_get::<Option<i64>, _>(index)?;
        let name = record.get(&column.field.name).and_then(Value::as_str);
        links.insert(column.field.name.clone(), link_entry(id, name));
    }
    if !links.is_empty() {
        record.insert(LINKS_KEY.to_owned(), Value::Object(links));
    }
    Ok(())
}

/// The link columns among `columns`, in order.
fn link_columns<'a, 's>(columns: &'a [Column<'s>]) -> impl Iterator<Item = &'a Column<'s>> {
    columns.iter().filter(|column| matches!(column.kind, ColumnKind::Link(_)))
}

/// One link's entry in `_links`: its target's id and name, or `null` when it is empty.
fn link_entry(id: Option<i64>, name: Option<&str>) -> Value {
    match (id, name) {
        (Some(id), Some(name)) => json!({"id": id, "name": name}),
        _ => Value::Null,
    }
}

/// The row's version in microseconds, read from position `index` of `row` (the last item
/// `select_by_id` and `select_single` select, after the columns' [`columns_width`] items).
///
/// # Errors
/// [`sqlx::Error`] if the position does not hold a `bigint`.
pub(crate) fn read_micros(row: &PgRow, index: usize) -> Result<i64, sqlx::Error> {
    row.try_get::<i64, _>(index)
}

/// The id and name of a standalone record's row (its first two columns), and the record with
/// them and every column of `columns` after them (with `_links`, as [`read_columns`]).
///
/// # Errors
/// [`sqlx::Error`] if a column does not hold the type its field reads as.
pub(crate) fn read_record(
    row: &PgRow,
    columns: &[Column<'_>],
) -> Result<(i64, Record), sqlx::Error> {
    const COLUMNS_FROM: usize = 2;
    let id: i64 = row.try_get(0_usize)?;
    let name: String = row.try_get(1_usize)?;
    let mut record = Record::new();
    record.insert("id".to_owned(), Value::from(id));
    record.insert("name".to_owned(), Value::String(name));
    read_columns(row, (columns, COLUMNS_FROM), &mut record)?;
    Ok((id, record))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::Shape;
    use crate::shape::tests::sample_schema;

    #[test]
    fn a_link_entry_holds_the_id_and_name_or_is_null_when_empty() {
        assert_eq!(link_entry(Some(4), Some("Acme")), json!({"id": 4, "name": "Acme"}));
        assert_eq!(link_entry(None, None), Value::Null);
    }

    #[test]
    fn each_link_column_takes_one_more_item_for_its_id() {
        let schema = sample_schema();
        let order = Shape::of(&schema, "order").unwrap();
        // Nine columns, two of them links.
        assert_eq!(columns_width(&order.columns), 11);
        let party = Shape::of(&schema, "party").unwrap();
        assert_eq!(columns_width(&party.columns), 1);
    }
}
