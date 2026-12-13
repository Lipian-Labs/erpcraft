// SPDX-License-Identifier: AGPL-3.0-only
//! Writing records on the caller's connection: insert a record and its rows, update the columns
//! that changed, rewrite a table field's rows, delete a record. Every refusal of the database is
//! turned into an error a client can act on (`db_error`); nothing here opens or commits a
//! transaction.

use sqlx::{AssertSqlSafe, PgConnection, Row};

use super::db_error::map_write_error;
use super::links::Resolved;
use crate::error::RecordError;
use crate::policy::Operation;
use crate::shape::{ChildTable, Column, Shape};
use crate::sql::{
    Changes, DeleteIf, NameValue, SqlValue, bind_all, delete_record, delete_rows, insert_record,
    insert_row, update_record,
};
use crate::version::Stamp;

/// A new record's name: bound, or made by the database.
#[derive(Debug, Clone)]
pub(crate) enum NewName {
    /// The naming rule's value.
    Given(String),
    /// A random UUID from the database.
    Random,
}

/// Inserts a standalone record of `shape` and its child rows in `tenant`; returns its id.
///
/// # Errors
/// The database's refusal as [`RecordError::Conflict`] or [`RecordError::Invalid`], or
/// [`RecordError::Database`].
pub(crate) async fn insert(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, name, resolved): (i64, NewName, Resolved),
) -> Result<i64, RecordError> {
    let (columns, values) = writable(&shape.columns, resolved.columns);
    let name_value = match &name {
        NewName::Given(_) => NameValue::Bound,
        NewName::Random => NameValue::Random,
    };
    let mut query =
        sqlx::query(AssertSqlSafe(insert_record(shape, &columns, name_value))).bind(tenant);
    if let NewName::Given(name) = name {
        query = query.bind(name);
    }
    let row = bind_all(query, values)
        .fetch_one(&mut *conn)
        .await
        .map_err(|error| map_write_error(error, shape, Operation::Create))?;
    let id: i64 = row.try_get(0_usize)?;
    for (child, rows) in shape.children.iter().zip(resolved.children) {
        write_rows(conn, (shape, child, Operation::Create), (tenant, id, rows)).await?;
    }
    Ok(id)
}

/// What a change writes: the values of the columns that changed and the new name, if any.
#[derive(Debug)]
pub(crate) struct Update<'c, 's> {
    /// The record's id; `None` for a single record type's record.
    pub(crate) id: Option<i64>,
    /// The columns that changed.
    pub(crate) columns: Vec<&'c Column<'s>>,
    /// Their new values, in the same order.
    pub(crate) values: Vec<SqlValue>,
    /// The new name, if it changed.
    pub(crate) rename: Option<String>,
}

/// Updates the changed columns (and `modified_at`) of a record of `shape` in `tenant`.
///
/// # Errors
/// [`RecordError::NotFound`] if no row was updated; the database's refusal as
/// [`RecordError::Conflict`] or [`RecordError::Invalid`]; [`RecordError::Database`].
pub(crate) async fn update(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, update): (i64, Update<'_, '_>),
) -> Result<(), RecordError> {
    let changes = Changes { columns: &update.columns, rename: update.rename.is_some() };
    let mut query = sqlx::query(AssertSqlSafe(update_record(shape, changes))).bind(tenant);
    if let Some(id) = update.id {
        query = query.bind(id);
    }
    let mut query = bind_all(query, update.values);
    if let Some(name) = update.rename {
        query = query.bind(name);
    }
    let done = query
        .execute(&mut *conn)
        .await
        .map_err(|error| map_write_error(error, shape, Operation::Change))?;
    if done.rows_affected() == 0 {
        return Err(RecordError::NotFound);
    }
    Ok(())
}

/// Replaces every row of table field `child` of record `parent` with `rows`, numbered from 1.
/// A read-only table field is never touched: its rows are not the generic path's to write.
///
/// # Errors
/// The database's refusal, mapped as for the record during `operation`, or
/// [`RecordError::Database`].
pub(crate) async fn write_rows(
    conn: &mut PgConnection,
    (shape, child, operation): (&Shape<'_>, &ChildTable<'_>, Operation),
    (tenant, parent, rows): (i64, i64, Vec<Vec<SqlValue>>),
) -> Result<(), RecordError> {
    if child.field.read_only {
        return Ok(());
    }
    let refused = |error| map_write_error(error, shape, operation);
    sqlx::query(AssertSqlSafe(delete_rows(child)))
        .bind(tenant)
        .bind(parent)
        .execute(&mut *conn)
        .await
        .map_err(refused)?;
    let statement = insert_row(child);
    for (idx, row) in (1_i32..).zip(rows) {
        let (_, values) = writable(&child.columns, row);
        let query =
            sqlx::query(AssertSqlSafe(statement.clone())).bind(tenant).bind(parent).bind(idx);
        bind_all(query, values).execute(&mut *conn).await.map_err(refused)?;
    }
    Ok(())
}

/// Deletes the standalone record `id` of `shape` in `tenant`, only while its version is
/// `only_at` when that is given; its rows go with it. The version is compared in the delete's
/// own statement, so a change committed since the caller read the record (which a delete does
/// not lock first) cannot slip between the comparison and the delete.
///
/// # Errors
/// [`RecordError::NotFound`] if no row was deleted and no version was given, and
/// [`RecordError::PreconditionFailed`] if one was (the record changed or went meanwhile); the
/// database's refusal (a record still linked to) as [`RecordError::Conflict`];
/// [`RecordError::Database`].
pub(crate) async fn delete(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, id, only_at): (i64, i64, Option<Stamp>),
) -> Result<(), RecordError> {
    let condition = if only_at.is_some() { DeleteIf::Version } else { DeleteIf::Any };
    let mut query =
        sqlx::query(AssertSqlSafe(delete_record(shape, condition))).bind(tenant).bind(id);
    if let Some(Stamp(micros)) = only_at {
        query = query.bind(micros);
    }
    let done = query
        .execute(&mut *conn)
        .await
        .map_err(|error| map_write_error(error, shape, Operation::Delete))?;
    match (done.rows_affected(), only_at) {
        (0, None) => Err(RecordError::NotFound),
        (0, Some(_)) => Err(RecordError::PreconditionFailed),
        _ => Ok(()),
    }
}

/// The writable columns of `columns` and their values, leaving read-only ones out.
fn writable<'c, 's>(
    columns: &'c [Column<'s>],
    values: Vec<SqlValue>,
) -> (Vec<&'c Column<'s>>, Vec<SqlValue>) {
    columns.iter().zip(values).filter(|(column, _)| !column.field.read_only).unzip()
}
