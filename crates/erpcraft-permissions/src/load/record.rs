// SPDX-License-Identifier: AGPL-3.0-only
//! Loading the facts a decision reads from one stored record: its id and the values of its link
//! fields, found by id or by name within the tenant; or from several records by id at once
//! ([`load_records`]), for a reader that decides many rows with one [`crate::Policy`].
//!
//! The table and columns come from the checked schema ([`Schema::table_ident`],
//! [`Schema::link_columns`]); the tenant, id and name are bind values. Records have no owner yet
//! (#62), so the owner is left unknown.

use std::collections::BTreeMap;

use erpcraft_auth::TenantId;
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::{LinkColumn, Schema};
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, Row};

use crate::error::PermissionError;

/// How a request names one record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKey<'k> {
    /// By its numeric id (`/by-id/{id}`).
    Id(i64),
    /// By its name (`/{name}`), unique within the tenant.
    Name(&'k str),
}

/// The facts of the record `key` names, of record type `record_type` in `tenant`.
///
/// # Errors
/// [`PermissionError::NotFound`] if the tenant has no such record, [`PermissionError::Schema`]
/// for a record type the schema lacks, or [`PermissionError::Database`].
pub(crate) async fn load_record(
    conn: &mut PgConnection,
    schema: &Schema,
    (tenant, record_type, key): (TenantId, &str, RecordKey<'_>),
) -> Result<RecordFacts, PermissionError> {
    let table = schema.table_ident(record_type)?;
    let links = schema.link_columns(record_type)?;
    let mut columns = vec!["\"id\"".to_owned()];
    columns.extend(links.iter().map(|link| link.column.quoted()));
    let key_column = match key {
        RecordKey::Id(_) => "\"id\"",
        RecordKey::Name(_) => "\"name\"",
    };
    // Identifiers from the checked schema and fixed text only; every value is a bind.
    let sql = format!(
        "SELECT {} FROM {} WHERE \"tenant_id\" = $1 AND {key_column} = $2",
        columns.join(", "),
        table.quoted()
    );
    let query = sqlx::query(AssertSqlSafe(sql)).bind(tenant.0);
    let query = match key {
        RecordKey::Id(id) => query.bind(id),
        RecordKey::Name(name) => query.bind(name.to_owned()),
    };
    let Some(row) = query.fetch_optional(conn).await? else {
        return Err(PermissionError::NotFound);
    };
    facts_from_row(&row, &links)
}

/// The facts of each record of `record_type` in `tenant` whose id is in `ids`, by id, in one
/// query; an id the tenant has no record for is left out.
///
/// # Errors
/// [`PermissionError::Schema`] for a record type the schema lacks, or
/// [`PermissionError::Database`].
pub(crate) async fn load_records(
    conn: &mut PgConnection,
    schema: &Schema,
    (tenant, record_type, ids): (TenantId, &str, &[i64]),
) -> Result<BTreeMap<i64, RecordFacts>, PermissionError> {
    let table = schema.table_ident(record_type)?;
    let links = schema.link_columns(record_type)?;
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut columns = vec!["\"id\"".to_owned()];
    columns.extend(links.iter().map(|link| link.column.quoted()));
    // Identifiers from the checked schema and fixed text only; the tenant and ids are binds.
    let sql = format!(
        "SELECT {} FROM {} WHERE \"tenant_id\" = $1 AND \"id\" = ANY($2)",
        columns.join(", "),
        table.quoted()
    );
    let rows =
        sqlx::query(AssertSqlSafe(sql)).bind(tenant.0).bind(ids.to_vec()).fetch_all(conn).await?;
    let mut found = BTreeMap::new();
    for row in &rows {
        let facts = facts_from_row(row, &links)?;
        if let Some(id) = facts.id {
            found.insert(id, facts);
        }
    }
    Ok(found)
}

/// The id in the first column, then each link's value in the order of `links`.
fn facts_from_row(row: &PgRow, links: &[LinkColumn]) -> Result<RecordFacts, PermissionError> {
    let id: i64 = row.try_get(0_usize)?;
    let mut facts = RecordFacts::stored(id);
    for (index, link) in (1_usize..).zip(links) {
        let value: Option<i64> = row.try_get(index)?;
        facts = facts.link(&link.field, value);
    }
    Ok(facts)
}
