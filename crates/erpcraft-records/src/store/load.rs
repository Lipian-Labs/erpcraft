// SPDX-License-Identifier: AGPL-3.0-only
//! Reading stored records on the caller's connection: a name turned into its id, one record or
//! a single record type's record with its child rows and its version, the rows of a page's
//! records, a lock on a record about to change, and a single record's link ids for the
//! permission check. Every record and row read carries its links' ids in `_links` (`sql`'s
//! `decode`).

use erpcraft_api::Record;
use erpcraft_core::permissions::RecordFacts;
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, Row};

use crate::error::RecordError;
use crate::scope::Key;
use crate::shape::{ChildTable, ColumnKind, Shape};
use crate::sql::{
    columns_width, lock_record, read_columns, read_micros, read_record, select_by_id,
    select_id_by_name, select_rows, select_single, select_single_links,
};
use crate::version::Stamp;

/// The id of the standalone record `key` names in `tenant`: a name is looked up once, an id is
/// taken as given (the permission check that follows finds whether it exists).
///
/// # Errors
/// [`RecordError::NotFound`] for a name the tenant has no record of;
/// [`RecordError::NotAllowedHere`] for [`Key::Single`]; [`RecordError::Database`].
pub(crate) async fn record_id(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, key): (i64, Key<'_>),
) -> Result<i64, RecordError> {
    match key {
        Key::Id(id) => Ok(id),
        Key::Name(name) => {
            let row = sqlx::query(AssertSqlSafe(select_id_by_name(&shape.table)))
                .bind(tenant)
                .bind(name.to_owned())
                .fetch_optional(&mut *conn)
                .await?;
            let row = row.ok_or(RecordError::NotFound)?;
            Ok(row.try_get::<i64, _>(0_usize)?)
        }
        Key::Single => {
            Err(RecordError::NotAllowedHere("This record type's records have names and ids."))
        }
    }
}

/// A stored record and its version, read by one statement (its child rows by the next ones, in
/// the same transaction).
#[derive(Debug)]
pub(crate) struct Loaded {
    /// The record, in the shape it travels.
    pub(crate) record: Record,
    /// Its row's version.
    pub(crate) stamp: Stamp,
}

/// Columns a standalone record's row starts with before its fields: `id` and `name`.
const ID_AND_NAME: usize = 2;

/// The standalone record `id` of `tenant`, with its child rows and its version.
///
/// # Errors
/// [`RecordError::NotFound`] if the tenant has no such record; [`RecordError::Database`].
pub(crate) async fn load_record(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, id): (i64, i64),
) -> Result<Loaded, RecordError> {
    let row = sqlx::query(AssertSqlSafe(select_by_id(shape)))
        .bind(tenant)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(RecordError::NotFound)?;
    let micros = read_micros(&row, ID_AND_NAME.saturating_add(columns_width(&shape.columns)))?;
    let stamp = Stamp::of_record(id, micros);
    let mut records = vec![read_record(&row, &shape.columns)?];
    attach_rows(conn, shape, (tenant, &mut records)).await?;
    let record = records.pop().map(|(_, record)| record).ok_or(RecordError::NotFound)?;
    Ok(Loaded { record, stamp })
}

/// The record of single record type `shape` of `tenant`, with its version.
///
/// # Errors
/// [`RecordError::NotFound`] if the tenant has no row (the database gives every tenant one);
/// [`RecordError::Database`].
pub(crate) async fn load_single(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    tenant: i64,
) -> Result<Loaded, RecordError> {
    let row = sqlx::query(AssertSqlSafe(select_single(shape)))
        .bind(tenant)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(RecordError::NotFound)?;
    let mut record = Record::new();
    read_columns(&row, (&shape.columns, 0), &mut record)?;
    let stamp = Stamp::of_single(read_micros(&row, columns_width(&shape.columns))?);
    Ok(Loaded { record, stamp })
}

/// The stored record a key names after a change: by id for a standalone record type, by the
/// tenant for a single one.
///
/// # Errors
/// As [`load_record`] and [`load_single`].
pub(crate) async fn reload(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, id): (i64, Option<i64>),
) -> Result<Loaded, RecordError> {
    match id {
        Some(id) => load_record(conn, shape, (tenant, id)).await,
        None => load_single(conn, shape, tenant).await,
    }
}

/// Adds every table field of `shape` to each of `records` (`(id, record)` pairs), as an array of
/// its rows in `idx` order, with one query per table field.
///
/// # Errors
/// [`RecordError::Database`].
pub(crate) async fn attach_rows(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, records): (i64, &mut [(i64, Record)]),
) -> Result<(), RecordError> {
    let ids: Vec<i64> = records.iter().map(|(id, _)| *id).collect();
    for child in &shape.children {
        for (_, record) in records.iter_mut() {
            record.insert(child.field.name.clone(), Value::Array(Vec::new()));
        }
        let rows = sqlx::query(AssertSqlSafe(select_rows(child)))
            .bind(tenant)
            .bind(ids.clone())
            .fetch_all(&mut *conn)
            .await?;
        for row in &rows {
            attach_row(row, child, records)?;
        }
    }
    Ok(())
}

/// Appends one child row (its parent's id first) to its parent among `records`.
fn attach_row(
    row: &PgRow,
    child: &ChildTable<'_>,
    records: &mut [(i64, Record)],
) -> Result<(), RecordError> {
    let parent: i64 = row.try_get(0_usize)?;
    let mut values = Record::new();
    read_columns(row, (&child.columns, 1), &mut values)?;
    let found = records.iter_mut().find(|(id, _)| *id == parent);
    if let Some((_, record)) = found
        && let Some(Value::Array(rows)) = record.get_mut(&child.field.name)
    {
        rows.push(Value::Object(values));
    }
    Ok(())
}

/// Locks the record about to change until the transaction ends: `id` for a standalone record
/// type, `None` for a single one.
///
/// # Errors
/// [`RecordError::NotFound`] if the record is gone; [`RecordError::Database`].
pub(crate) async fn lock(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, id): (i64, Option<i64>),
) -> Result<(), RecordError> {
    let query = sqlx::query(AssertSqlSafe(lock_record(shape))).bind(tenant);
    let query = match id {
        Some(id) => query.bind(id),
        None => query,
    };
    query.fetch_optional(&mut *conn).await?.map(|_| ()).ok_or(RecordError::NotFound)
}

/// What the permission decision reads from a single record type's record: its link ids (it has
/// no id and no owner).
///
/// # Errors
/// [`RecordError::NotFound`] if the tenant has no row; [`RecordError::Database`].
pub(crate) async fn single_facts(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    tenant: i64,
) -> Result<RecordFacts, RecordError> {
    let row = sqlx::query(AssertSqlSafe(select_single_links(shape)))
        .bind(tenant)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(RecordError::NotFound)?;
    let links = shape.columns.iter().filter(|column| matches!(column.kind, ColumnKind::Link(_)));
    let mut facts = RecordFacts::new_record();
    for (index, column) in (1_usize..).zip(links) {
        facts = facts.link(&column.field.name, row.try_get::<Option<i64>, _>(index)?);
    }
    Ok(facts)
}
