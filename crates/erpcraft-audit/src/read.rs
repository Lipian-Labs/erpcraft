// SPDX-License-Identifier: AGPL-3.0-only
//! [`history`]: a record's audit rows, newest first, a page at a time, for a principal allowed
//! to read the record.
//!
//! The permission check is `erpcraft_permissions::authorize` with `read` on the stored record, the
//! same check that guards reading the record itself, so a user restricted to one company sees
//! the history of that company's records only. The rows are then read by tenant, record type and
//! record id, so another tenant's rows are never reached. Paging is by cursor: a page ends where
//! the next one starts, at the last row's id ([`Page::before`]).
//!
//! Read is decided on the record as it is now, so each page then goes through the `hide` module:
//! a link value the reader's user permissions would refuse today is replaced by `null` and its
//! field named in [`HistoryEntry::hidden`]; rows are never dropped.

use erpcraft_auth::clock::Timestamp;
use erpcraft_auth::{AgentKeyId, Principal, UserId};
use erpcraft_core::audit::{Changes, Operation};
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{RecordKey, Request, Subject, authorize};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::error::AuditLogError;
use crate::hide::hide_restricted_links;
use crate::write::AuditId;

/// Rows in a page when the request names no limit.
pub const DEFAULT_LIMIT: u16 = 20;
/// The most rows a page may hold.
pub const MAX_LIMIT: u16 = 100;

/// Which rows of a history to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Only rows older than this one (the last row of the previous page); `None` for the
    /// newest.
    pub before: Option<AuditId>,
    /// How many rows at most, from 1 to [`MAX_LIMIT`].
    pub limit: u16,
}

impl Default for Page {
    fn default() -> Self {
        Self { before: None, limit: DEFAULT_LIMIT }
    }
}

/// Whose history to read, for whom.
#[derive(Debug, Clone, Copy)]
pub struct HistoryRequest<'a> {
    /// Who asks.
    pub principal: Principal,
    /// The record's record type.
    pub record_type: &'a str,
    /// The record's id.
    pub record_id: i64,
    /// Which rows.
    pub page: Page,
}

/// Who acted, as the row stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredActor {
    /// A user of the tenant.
    User(UserId),
    /// ERPCraft itself, and which part of it.
    System(String),
}

/// One audit row of a record's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// The row's id.
    pub id: AuditId,
    /// The record's name when the row was written, if the row may keep it.
    pub record_name: Option<String>,
    /// What happened.
    pub operation: Operation,
    /// Who did it.
    pub actor: StoredActor,
    /// The agent key the change came through, if it came through one (then `actor` is the user the
    /// key acts as).
    pub agent: Option<AgentKeyId>,
    /// When: the start of the transaction that wrote the row.
    pub recorded_at: Timestamp,
    /// What changed, with the link values the reader may not see replaced by `null`.
    pub changes: Changes,
    /// The fields of `changes` with a value replaced by `null` because the reader's user
    /// permissions would refuse it, in the order of the changes; empty when nothing is hidden.
    pub hidden: Vec<String>,
}

const SELECT: &str = "SELECT id, record_name::text, operation::text, user_id, \
            system_actor::text, (extract(epoch FROM recorded_at) * 1000000)::bigint, \
            changes::text, agent_key_id \
       FROM audit_log \
      WHERE tenant_id = $1 AND record_type = $2 AND record_id = $3 \
        AND ($4::bigint IS NULL OR id < $4) \
      ORDER BY id DESC \
      LIMIT $5";

/// The rows of the record `request` names, newest first, if its principal may read the record,
/// with the link values the principal's user permissions refuse hidden
/// ([`HistoryEntry::hidden`]).
///
/// Run it in a transaction at `REPEATABLE READ` or stricter (the server's read-only transaction
/// is), and nothing else between the read check and the hiding: both read the same snapshot only
/// then. At `READ COMMITTED` each statement sees what has committed by its start, so a user
/// permission removed or a record renamed in between could be seen by one and not the other, and
/// the page judged by rules other than the ones that let the reader read the record. It takes a
/// connection, not a transaction, because the tests call it on bare connections.
///
/// # Errors
/// [`AuditLogError::InvalidLimit`] for a page of no rows or more than [`MAX_LIMIT`];
/// [`AuditLogError::Permission`] if the principal may not read the record or the tenant has no
/// such record (a deleted record's history is not readable this way yet);
/// [`AuditLogError::Corrupt`] or [`AuditLogError::Json`] for a stored row the table's rules
/// should have kept out; or [`AuditLogError::Database`].
pub async fn history(
    conn: &mut PgConnection,
    schema: &Schema,
    request: &HistoryRequest<'_>,
) -> Result<Vec<HistoryEntry>, AuditLogError> {
    let limit = checked_limit(request.page.limit)?;
    let ask = Request {
        principal: request.principal,
        record_type: request.record_type,
        operation: PermissionType::Read,
        subject: Subject::Stored(RecordKey::Id(request.record_id)),
    };
    authorize(conn, schema, &ask).await?;
    page_rows(conn, schema, (request, limit)).await
}

/// The rows of the record `request` names, newest first, at most `limit` (a checked
/// [`checked_limit`]), with the link values `request.principal` may not see hidden; no read
/// check on the record: the caller has made it.
pub(crate) async fn page_rows(
    conn: &mut PgConnection,
    schema: &Schema,
    (request, limit): (&HistoryRequest<'_>, i64),
) -> Result<Vec<HistoryEntry>, AuditLogError> {
    let rows = sqlx::query(SELECT)
        .bind(request.principal.tenant_id.0)
        .bind(request.record_type)
        .bind(request.record_id)
        .bind(request.page.before.map(|id| id.0))
        .bind(limit)
        .fetch_all(&mut *conn)
        .await?;
    let mut entries = rows.iter().map(entry_from_row).collect::<Result<Vec<_>, _>>()?;
    hide_restricted_links(conn, schema, (request, entries.as_mut_slice())).await?;
    Ok(entries)
}

/// `limit` as the query's `LIMIT`, if it is from 1 to [`MAX_LIMIT`].
pub(crate) fn checked_limit(limit: u16) -> Result<i64, AuditLogError> {
    if (1..=MAX_LIMIT).contains(&limit) {
        Ok(i64::from(limit))
    } else {
        Err(AuditLogError::InvalidLimit)
    }
}

/// One row of [`SELECT`] as a [`HistoryEntry`].
pub(crate) fn entry_from_row(row: &PgRow) -> Result<HistoryEntry, AuditLogError> {
    let operation: String = row.try_get(2_usize)?;
    let operation =
        Operation::parse(&operation).ok_or(AuditLogError::Corrupt { column: "operation" })?;
    let user_id: Option<i64> = row.try_get(3_usize)?;
    let system_actor: Option<String> = row.try_get(4_usize)?;
    let actor = match (user_id, system_actor) {
        (Some(user), None) => StoredActor::User(UserId(user)),
        (None, Some(system)) => StoredActor::System(system),
        _ => return Err(AuditLogError::Corrupt { column: "user_id" }),
    };
    let changes: String = row.try_get(6_usize)?;
    Ok(HistoryEntry {
        id: AuditId(row.try_get(0_usize)?),
        record_name: row.try_get(1_usize)?,
        operation,
        actor,
        agent: row.try_get::<Option<i64>, _>(7_usize)?.map(AgentKeyId),
        recorded_at: Timestamp::from_unix_micros(row.try_get(5_usize)?),
        changes: serde_json::from_str(&changes)?,
        hidden: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_holds_from_one_to_the_maximum_rows() {
        assert_eq!(checked_limit(1).unwrap(), 1);
        assert_eq!(checked_limit(MAX_LIMIT).unwrap(), i64::from(MAX_LIMIT));
        assert_eq!(checked_limit(Page::default().limit).unwrap(), i64::from(DEFAULT_LIMIT));
        for refused in [0, 101, u16::MAX] {
            assert!(matches!(checked_limit(refused), Err(AuditLogError::InvalidLimit)));
        }
    }
}
