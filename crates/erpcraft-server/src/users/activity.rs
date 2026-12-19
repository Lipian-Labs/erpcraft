// SPDX-License-Identifier: AGPL-3.0-only
//! What one user did: `GET /api/v1/users/{name}/activity` and
//! `GET /api/v1/users/by-id/{id}/activity`, a page of the user's audit rows across records, newest
//! first, from `erpcraft_audit::user_activity`.
//!
//! - **Who may read it**: the user themself, or a caller who may read that user's record (a
//!   System Manager by the standard rules). Anyone else, and a user that does not exist, get the
//!   same `404 NOT_FOUND`: the name is turned into an id with no permission check, and the audit
//!   reader's refusal and "no such user" read alike (`respond`'s history errors).
//! - **Which rows**: only those of records the caller may read now, each with the link values
//!   the caller's user permissions refuse hidden, as a record's history shows them; rows of a
//!   record that is gone are left out. A page is full whenever that many rows are left to show;
//!   `meta.cursor` is where the next page starts and `meta.has_more` says one may follow (the
//!   reader stops looking after a bound, so a page can come back short, or empty, with a
//!   cursor).
//! - Paged as a record's history is (`cursor`, a row id; `limit`, 20 by default and 1 to 100),
//!   with no filters, in one read-only transaction (one snapshot for the checks and the rows).
//!   Not mounted for the agents' endpoint: the user routes are not among its routes.

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use erpcraft_api::{ActivityEntry, Envelope, ListQuery, Meta};
use erpcraft_audit::{ActivityRequest, AuditLogError, Page, user_activity};
use erpcraft_auth::{Principal, UserId};
use erpcraft_permissions::PermissionError;
use sqlx::PgConnection;

use super::access::user_id_by_name;
use super::context::{UserContext, user_name};
use crate::app::AppState;
use crate::db::begin_read_only;
use crate::records::{BAD_QUERY, before_of, history_limit, wire_entry};
use crate::respond::{ServerError, envelope_response, error_response};

/// The status of an activity page.
const ACTIVITY_STATUS: StatusCode = StatusCode::OK;

/// The text of an activity query that carries filters.
const NO_FILTERS: &str = "A user's activity takes no filters: only cursor and limit.";

/// The text of a path whose id is not a whole number.
const BAD_ID: &str = "The id in the path is not a whole number.";

/// How the path names the user.
#[derive(Debug)]
enum UserKey {
    /// By name (the email), percent-decoded.
    Name(String),
    /// By id.
    Id(UserId),
}

/// `GET` on a user's activity by name.
pub(crate) async fn get_activity(
    State(state): State<AppState>,
    context: UserContext,
    name: Result<Path<String>, PathRejection>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Response {
    let key = user_name(name).map(UserKey::Name);
    answer(&state, &context, (key, query)).await
}

/// `GET` on a user's activity by id.
pub(crate) async fn get_activity_by_id(
    State(state): State<AppState>,
    context: UserContext,
    id: Result<Path<String>, PathRejection>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Response {
    let key = user_name(id).and_then(|text| {
        let id = text.parse::<i64>().map_err(|source| ServerError::malformed(BAD_ID, source))?;
        Ok(UserKey::Id(UserId(id)))
    });
    answer(&state, &context, (key, query)).await
}

/// The page, or the error as the client sees it.
async fn answer(
    state: &AppState,
    context: &UserContext,
    (key, query): (Result<UserKey, ServerError>, Result<Query<ListQuery>, QueryRejection>),
) -> Response {
    let page = match key {
        Ok(key) => activity_page(state, context, (key, query)).await,
        Err(error) => Err(error),
    };
    page.unwrap_or_else(|error| error_response(&error, &context.request_id))
}

async fn activity_page(
    state: &AppState,
    context: &UserContext,
    (key, query): (UserKey, Result<Query<ListQuery>, QueryRejection>),
) -> Result<Response, ServerError> {
    let Query(query) = query.map_err(|source| ServerError::malformed(BAD_QUERY, source))?;
    if !query.filters.is_empty() {
        return Err(ServerError::BadRequest(NO_FILTERS));
    }
    let page =
        Page { before: before_of(query.cursor.as_deref())?, limit: history_limit(query.limit)? };
    let principal = context.principal;
    let mut tx =
        begin_read_only(state.pool(), principal.tenant_id).await.map_err(ServerError::Database)?;
    let user = user_id(&mut tx, (principal, key)).await?;
    let request = ActivityRequest { principal, user, page };
    let found = user_activity(&mut tx, state.records().schema(), &request).await;
    let found = found.map_err(ServerError::History)?;
    tx.commit().await.map_err(ServerError::Database)?;
    let entries = found.entries.into_iter().map(wire_activity).collect::<Result<Vec<_>, _>>()?;
    let next = found.next.map(|id| id.0.to_string());
    let meta = Meta::page(context.request_id.as_str(), next);
    Ok(envelope_response(ACTIVITY_STATUS, &Envelope::ok(entries, meta)))
}

/// The id of the user `key` names. A name no user has is answered as the audit reader answers a
/// user the caller may not read, so the two can't be told apart.
async fn user_id(
    conn: &mut PgConnection,
    (principal, key): (Principal, UserKey),
) -> Result<UserId, ServerError> {
    match key {
        UserKey::Id(id) => Ok(id),
        UserKey::Name(name) => user_id_by_name(conn, (principal, &name))
            .await?
            .ok_or(ServerError::History(AuditLogError::Permission(PermissionError::NotFound))),
    }
}

/// An activity row as the wire carries it.
fn wire_activity(row: erpcraft_audit::ActivityEntry) -> Result<ActivityEntry, ServerError> {
    Ok(ActivityEntry {
        record_type: row.record_type,
        record_id: row.record_id,
        entry: wire_entry(row.entry)?,
    })
}

#[cfg(test)]
mod tests {
    use erpcraft_audit::{AuditId, HistoryEntry, StoredActor};
    use erpcraft_auth::clock::Timestamp;
    use erpcraft_core::audit::{Changes, Operation};

    use super::*;

    #[test]
    fn an_activity_row_goes_on_the_wire_with_its_record() {
        let row = erpcraft_audit::ActivityEntry {
            record_type: "company".to_owned(),
            record_id: 4,
            entry: HistoryEntry {
                id: AuditId(7),
                record_name: Some("Acme".to_owned()),
                operation: Operation::Create,
                actor: StoredActor::User(UserId(3)),
                agent: None,
                recorded_at: Timestamp::from_unix_micros(1_768_469_400_000_000),
                changes: Changes::default(),
                hidden: Vec::new(),
            },
        };
        let wire = wire_activity(row).unwrap();
        assert_eq!((wire.record_type.as_str(), wire.record_id), ("company", 4));
        assert_eq!((wire.entry.id, wire.entry.at.as_str()), (7, "2026-01-15T09:30:00Z"));
    }
}
