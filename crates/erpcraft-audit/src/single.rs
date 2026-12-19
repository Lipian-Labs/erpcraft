// SPDX-License-Identifier: AGPL-3.0-only
//! [`single_history`]: the history of a single record type's one record (Tenant Settings), for a
//! principal allowed to read it.
//!
//! A single record has no id and no name: it is keyed by its tenant alone, and its audit rows
//! carry the tenant's id as the record id (as `erpcraft-records` writes them). `history`'s check
//! loads a stored record by id, which a single record type's table has no column for, so the
//! check here is the one `erpcraft-records` makes before reading the record: read, decided on the
//! record's link values (`Subject::New`), loaded by the tenant. The rows are then read as
//! `history` reads them, link values the principal may not see hidden.

use erpcraft_auth::TenantId;
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{PermissionError, Request, Subject, authorize};
use sqlx::{AssertSqlSafe, PgConnection, Row};

use crate::error::AuditLogError;
use crate::read::{HistoryEntry, HistoryRequest, checked_limit, page_rows};

/// The rows of the single record `request` names, newest first, if its principal may read the
/// record, with the link values the principal's user permissions refuse hidden
/// ([`HistoryEntry::hidden`]). `request.record_id` must be the principal's tenant's id, the key
/// of the record's rows.
///
/// Run it in a transaction at `REPEATABLE READ` or stricter (the server's read-only transaction
/// is), and nothing else between the read check and the hiding: both read the same snapshot only
/// then. At `READ COMMITTED` each statement sees what has committed by its start, so a user
/// permission removed or a record renamed in between could be seen by one and not the other, and
/// the page judged by rules other than the ones that let the reader read the record. It takes a
/// connection, not a transaction, because the tests call it on bare connections.
///
/// # Errors
/// [`AuditLogError::InvalidLimit`] for a page of no rows or more than [`crate::MAX_LIMIT`];
/// [`AuditLogError::Permission`] if the principal may not read the record, or when the record
/// type is not a single record type or `request.record_id` is not the tenant's (no such record:
/// [`PermissionError::NotFound`]); [`AuditLogError::Corrupt`] or [`AuditLogError::Json`] for a
/// stored row the table's rules should have kept out; or [`AuditLogError::Database`].
pub async fn single_history(
    conn: &mut PgConnection,
    schema: &Schema,
    request: &HistoryRequest<'_>,
) -> Result<Vec<HistoryEntry>, AuditLogError> {
    let limit = checked_limit(request.page.limit)?;
    let tenant = request.principal.tenant_id;
    if request.record_id != tenant.0 {
        return Err(AuditLogError::Permission(PermissionError::NotFound));
    }
    let facts = single_facts(conn, schema, (tenant, request.record_type)).await?;
    let ask = Request {
        principal: request.principal,
        record_type: request.record_type,
        operation: PermissionType::Read,
        subject: Subject::New(&facts),
    };
    authorize(conn, schema, &ask).await?;
    page_rows(conn, schema, (request, limit)).await
}

/// The link values of `tenant`'s record of single record type `record_type`, as the permission
/// decision reads a record.
///
/// # Errors
/// [`PermissionError::NotFound`] when `record_type` is not a single record type or the tenant has
/// no record of it; [`PermissionError::Schema`] for a record type the schema lacks;
/// [`AuditLogError::Database`].
pub(crate) async fn single_facts(
    conn: &mut PgConnection,
    schema: &Schema,
    (tenant, record_type): (TenantId, &str),
) -> Result<RecordFacts, AuditLogError> {
    let is_single = schema.get(record_type).is_some_and(|found| found.is_single());
    if !is_single {
        return Err(AuditLogError::Permission(PermissionError::NotFound));
    }
    let table = schema.table_ident(record_type).map_err(PermissionError::Schema)?;
    let links = schema.link_columns(record_type).map_err(PermissionError::Schema)?;
    let mut columns = vec!["\"tenant_id\"".to_owned()];
    columns.extend(links.iter().map(|link| link.column.quoted()));
    // Identifiers from the checked schema and fixed text only; the tenant is a bind.
    let sql =
        format!("SELECT {} FROM {} WHERE \"tenant_id\" = $1", columns.join(", "), table.quoted());
    let row = sqlx::query(AssertSqlSafe(sql)).bind(tenant.0).fetch_optional(&mut *conn).await?;
    let Some(row) = row else {
        return Err(AuditLogError::Permission(PermissionError::NotFound));
    };
    let mut facts = RecordFacts::new_record();
    for (index, link) in (1_usize..).zip(&links) {
        facts = facts.link(&link.field, row.try_get::<Option<i64>, _>(index)?);
    }
    Ok(facts)
}
