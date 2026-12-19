// SPDX-License-Identifier: AGPL-3.0-only
//! A record's history: `GET <item path>/history`, for a record named by name or by id, and for a
//! single record type's one record (`/api/v1/tenant-settings/history`). The rows come from
//! `erpcraft_audit::history`, which asks `erpcraft_permissions::authorize` for read on the record
//! first, so a user sees the history of exactly the records they may read. A single record's rows
//! carry its tenant's id as the record id, and come from `erpcraft_audit::single_history`, which
//! decides read on the record's link values, as reading the record does. Both hide the link values
//! of a row the user's user permissions refuse today (`null`, the field named in `hidden`).
//!
//! Everything runs in one read-only transaction (one snapshot): a name turned into its id
//! through the record store (whose refusal reads as a missing record, as a read's does), the
//! page of rows, and, when the page is full, a look one row further so `meta.has_more` is
//! exact. Rows come newest first; the cursor is the last row's id, and the next page holds the
//! rows older than it.

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use erpcraft_api::{Envelope, HistoryActor, HistoryEntry, ListQuery, Meta};
use erpcraft_audit::{AuditId, HistoryRequest, MAX_LIMIT, Page, StoredActor};
use erpcraft_core::audit::Changes;
use erpcraft_records::Key;
use serde_json::Value;
use sqlx::PgConnection;

use super::context::{RecordContext, RecordKey};
use super::read::{hide_refusal, page_limit, scope};
use crate::app::AppState;
use crate::auth::iso_8601;
use crate::changes::api_operation;
use crate::db::begin_read_only;
use crate::respond::{ServerError, envelope_response, error_response};

/// The status of a history page.
const HISTORY_STATUS: StatusCode = StatusCode::OK;

/// Rows read past a full page to learn whether an older page follows.
const PEEK_ROWS: u16 = 1;

/// The text of a cursor that is not a row id this route gave.
pub(crate) const BAD_CURSOR: &str =
    "The cursor is not one this history gave. Start again from the first page.";

/// The text of a query that is not `cursor` and `limit`.
pub(crate) const BAD_QUERY: &str = "The query could not be read: it takes cursor and limit.";

/// The text of a history query that carries filters, which only a list takes.
const NO_FILTERS: &str = "A record's history takes no filters: only cursor and limit.";

/// The log's text when an audit row's changes can't be written as JSON.
const CHANGES_NOT_WRITTEN: &str = "an audit row's changes could not be written as JSON";

/// `GET` on a record's history: one page of its audit rows, newest first.
pub(crate) async fn history(
    State(state): State<AppState>,
    context: RecordContext,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Response {
    match history_page(&state, &context, query).await {
        Ok(response) => response,
        Err(error) => error_response(&error, &context.request_id),
    }
}

async fn history_page(
    state: &AppState,
    context: &RecordContext,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Response, ServerError> {
    let Query(query) = query.map_err(|source| ServerError::malformed(BAD_QUERY, source))?;
    if !query.filters.is_empty() {
        return Err(ServerError::BadRequest(NO_FILTERS));
    }
    let page =
        Page { before: before_of(query.cursor.as_deref())?, limit: history_limit(query.limit)? };
    let mut tx = begin_read_only(state.pool(), context.principal.tenant_id)
        .await
        .map_err(ServerError::Database)?;
    let record_id = record_id(state, &mut tx, context).await?;
    let request = HistoryRequest {
        principal: context.principal,
        record_type: &context.target.record_type,
        record_id,
        page,
    };
    let rows = read_rows(state, &mut tx, &request).await?;
    let next = next_cursor(state, &mut tx, (&request, &rows)).await?;
    tx.commit().await.map_err(ServerError::Database)?;
    let entries = rows.into_iter().map(wire_entry).collect::<Result<Vec<_>, _>>()?;
    let meta = Meta::page(context.request_id.as_str(), next);
    Ok(envelope_response(HISTORY_STATUS, &Envelope::ok(entries, meta)))
}

/// The id of the record the path names: as given, the id of the record by that name (a record
/// the user may not read is answered as missing), or for a single record type the tenant's id,
/// which its audit rows carry (`single_history` checks read on it).
async fn record_id(
    state: &AppState,
    conn: &mut PgConnection,
    context: &RecordContext,
) -> Result<i64, ServerError> {
    match &context.key {
        RecordKey::Id(id) => Ok(*id),
        RecordKey::Name(name) => {
            let stored = state
                .records()
                .read(conn, scope(context), Key::Name(name))
                .await
                .map_err(hide_refusal)?;
            stored.id.ok_or(ServerError::Internal("a record read by name has no id"))
        }
        RecordKey::Single => Ok(context.principal.tenant_id.0),
        RecordKey::Collection => {
            Err(ServerError::Internal("a history was mounted on a collection path"))
        }
    }
}

/// The rows `request` asks for, through erpcraft-audit's permission-checked read: the single
/// record's for a single record type, the record's by id otherwise.
async fn read_rows(
    state: &AppState,
    conn: &mut PgConnection,
    request: &HistoryRequest<'_>,
) -> Result<Vec<erpcraft_audit::HistoryEntry>, ServerError> {
    let schema = state.records().schema();
    let is_single = schema.get(request.record_type).is_some_and(|found| found.is_single());
    let rows = if is_single {
        erpcraft_audit::single_history(conn, schema, request).await
    } else {
        erpcraft_audit::history(conn, schema, request).await
    };
    rows.map_err(ServerError::History)
}

/// The cursor of the next page: the last row's id when the page is full and an older row
/// exists, `None` otherwise.
async fn next_cursor(
    state: &AppState,
    conn: &mut PgConnection,
    (request, rows): (&HistoryRequest<'_>, &[erpcraft_audit::HistoryEntry]),
) -> Result<Option<String>, ServerError> {
    let Some(last) = rows.last() else { return Ok(None) };
    if rows.len() < usize::from(request.page.limit) {
        return Ok(None);
    }
    let page = Page { before: Some(last.id), limit: PEEK_ROWS };
    let older = read_rows(state, conn, &HistoryRequest { page, ..*request }).await?;
    Ok((!older.is_empty()).then(|| last.id.0.to_string()))
}

/// The row a cursor names: a positive whole number in decimal digits, or no cursor.
pub(crate) fn before_of(cursor: Option<&str>) -> Result<Option<AuditId>, ServerError> {
    let Some(text) = cursor else { return Ok(None) };
    let digits_only = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let id = text.parse::<i64>().ok().filter(|id| digits_only && *id > 0);
    id.map(|id| Some(AuditId(id))).ok_or(ServerError::BadRequest(BAD_CURSOR))
}

/// The page size asked for, as a list's: 20 when none, refused outside 1 to 100.
pub(crate) fn history_limit(asked: Option<u32>) -> Result<u16, ServerError> {
    let limit = page_limit(asked)?;
    u16::try_from(limit)
        .ok()
        .filter(|limit| *limit <= MAX_LIMIT)
        .ok_or(ServerError::BadRequest("The limit must be from 1 to 100."))
}

/// An audit row as the wire carries it.
pub(crate) fn wire_entry(entry: erpcraft_audit::HistoryEntry) -> Result<HistoryEntry, ServerError> {
    let actor = match entry.actor {
        StoredActor::User(user) => HistoryActor::User { user_id: user.0 },
        StoredActor::System(name) => HistoryActor::System { name },
    };
    Ok(HistoryEntry {
        id: entry.id.0,
        record_name: entry.record_name,
        operation: api_operation(entry.operation),
        actor,
        agent_key_id: entry.agent.map(|key| key.0),
        at: iso_8601(entry.recorded_at)?,
        changes: changes_json(&entry.changes)?,
        hidden: entry.hidden,
    })
}

/// An audit row's changes as JSON, as the audit log stores them.
fn changes_json(changes: &Changes) -> Result<Value, ServerError> {
    match serde_json::to_value(changes) {
        Ok(value) => Ok(value),
        Err(source) => Err(ServerError::StoredJson { what: CHANGES_NOT_WRITTEN, source }),
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_auth::clock::Timestamp;
    use erpcraft_auth::{AgentKeyId, UserId};
    use erpcraft_core::audit::Operation;
    use serde_json::json;

    use super::*;

    #[test]
    fn a_cursor_is_a_positive_row_id_in_digits() {
        assert_eq!(before_of(None).unwrap(), None);
        assert_eq!(before_of(Some("42")).unwrap(), Some(AuditId(42)));
        for bad in ["", "0", "-3", "+3", "4x", "99999999999999999999", " 4"] {
            assert!(matches!(before_of(Some(bad)), Err(ServerError::BadRequest(_))), "{bad:?}");
        }
    }

    #[test]
    fn the_limit_is_a_lists_20_by_default_and_1_to_100() {
        assert_eq!(history_limit(None).unwrap(), 20);
        assert_eq!(history_limit(Some(100)).unwrap(), 100);
        assert!(history_limit(Some(0)).is_err());
        assert!(history_limit(Some(101)).is_err());
    }

    #[test]
    fn an_audit_row_goes_on_the_wire_with_its_time_in_iso_8601() {
        let entry = erpcraft_audit::HistoryEntry {
            id: AuditId(7),
            record_name: Some("Acme".to_owned()),
            operation: Operation::Change,
            actor: StoredActor::User(UserId(3)),
            agent: Some(AgentKeyId(5)),
            // 2026-01-15T09:30:00Z, as in `auth::time`'s test; the micros go.
            recorded_at: Timestamp::from_unix_micros(1_768_469_400_250_000),
            changes: Changes::default(),
            hidden: vec!["company".to_owned()],
        };
        let wire = wire_entry(entry).unwrap();
        assert_eq!(wire.id, 7);
        assert_eq!(wire.operation, erpcraft_api::Operation::Change);
        assert_eq!(wire.actor, HistoryActor::User { user_id: 3 });
        assert_eq!(wire.agent_key_id, Some(5));
        assert_eq!(wire.at, "2026-01-15T09:30:00Z");
        assert_eq!(wire.changes, json!({"fields": [], "rows": []}));
        assert_eq!(wire.hidden, ["company"]);
    }
}
