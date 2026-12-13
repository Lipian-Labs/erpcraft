// SPDX-License-Identifier: AGPL-3.0-only
//! Rows read by the queries of `select` turned into records as they travel: every column
//! present, an empty one as `null`, in the types the `select` expressions give (text for data,
//! select, money, dates and links; `bigint` for ints; `boolean` for checks).

use erpcraft_api::Record;
use serde_json::Value;
use sqlx::Row;
use sqlx::postgres::PgRow;

use crate::shape::{Column, ColumnKind};
use crate::version::Stamp;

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

/// Adds `columns`, read from `row` starting at position `first`, to `record` under their field
/// names.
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
    Ok(())
}

/// The row's version, read from position `index` of `row` (the last item `select_by_id` and
/// `select_single` select).
///
/// # Errors
/// [`sqlx::Error`] if the position does not hold a `bigint`.
pub(crate) fn read_stamp(row: &PgRow, index: usize) -> Result<Stamp, sqlx::Error> {
    row.try_get::<i64, _>(index).map(Stamp)
}

/// The id and name of a standalone record's row (its first two columns), and the record with
/// them and every column of `columns` after them.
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
