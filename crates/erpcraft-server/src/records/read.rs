// SPDX-License-Identifier: AGPL-3.0-only
//! The two reading operations, for every record type: list (`GET` on a collection) and read
//! (`GET` on one record); a list may carry field filters (`erpcraft_api::ListQuery::filters`,
//! the same a change-feed list subscription takes). Each runs in a read-only transaction, so
//! the store's queries (the permission check, the record, its links and child rows) all see
//! one snapshot. A read of one record carries its version in `ETag` (a list carries none).

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use erpcraft_api::{DEFAULT_LIMIT, Envelope, ListQuery, MAX_LIMIT, Meta};
use erpcraft_meta::Operation;
use erpcraft_records::{PageRequest, RecordError, Scope};

use super::context::RecordContext;
use crate::app::AppState;
use crate::db::begin_read_only;
use crate::respond::{ServerError, envelope_response, error_response, ok_response, set_etag};

/// The text of a list query that can't be read.
const BAD_LIST_QUERY: &str = "The query could not be read: it takes cursor, limit and filters, \
     one JSON array of {field, op, value} filters of at most 16 KiB.";

/// `GET` on a collection: one page of records, in id order, only those that meet the query's
/// filters when it has any (checked before anything is read, `BAD_REQUEST` when refused).
pub(crate) async fn list(
    State(state): State<AppState>,
    context: RecordContext,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Response {
    match list_page(&state, &context, query).await {
        Ok(response) => response,
        Err(error) => error_response(&error, &context.request_id),
    }
}

/// `GET` on one record, by name, by id, or a single record type's one record.
pub(crate) async fn read(State(state): State<AppState>, context: RecordContext) -> Response {
    match read_one(&state, &context).await {
        Ok(response) => response,
        Err(error) => error_response(&error, &context.request_id),
    }
}

/// The scope of a request: who asks, through which agent key if any, about which record type.
pub(crate) fn scope(context: &RecordContext) -> Scope<'_> {
    Scope {
        principal: context.principal,
        agent: context.agent,
        record_type: &context.target.record_type,
    }
}

/// The success status of `operation` on the context's route.
pub(crate) fn success_status(
    context: &RecordContext,
    operation: Operation,
) -> Result<StatusCode, ServerError> {
    context
        .target
        .status_of(operation)
        .ok_or(ServerError::Internal("a route answered an operation it does not serve"))
}

async fn list_page(
    state: &AppState,
    context: &RecordContext,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Response, ServerError> {
    let Query(query) = query.map_err(|source| ServerError::malformed(BAD_LIST_QUERY, source))?;
    let page = PageRequest {
        cursor: query.cursor.as_deref(),
        limit: page_limit(query.limit)?,
        filters: &query.filters,
    };
    let status = success_status(context, Operation::List)?;
    let mut tx = begin_read_only(state.pool(), context.principal.tenant_id)
        .await
        .map_err(ServerError::Database)?;
    let page =
        state.records().list(&mut tx, scope(context), page).await.map_err(ServerError::Records)?;
    tx.commit().await.map_err(ServerError::Database)?;
    let meta = Meta::page(context.request_id.as_str(), page.next_cursor);
    Ok(envelope_response(status, &Envelope::ok(page.records, meta)))
}

async fn read_one(state: &AppState, context: &RecordContext) -> Result<Response, ServerError> {
    let key = context
        .key
        .as_key()
        .ok_or(ServerError::Internal("a read was mounted on a collection path"))?;
    let status = success_status(context, Operation::Read)?;
    let mut tx = begin_read_only(state.pool(), context.principal.tenant_id)
        .await
        .map_err(ServerError::Database)?;
    let stored = state.records().read(&mut tx, scope(context), key).await.map_err(hide_refusal)?;
    tx.commit().await.map_err(ServerError::Database)?;
    let mut response = ok_response(status, stored.record, &context.request_id);
    set_etag(&mut response, &stored.version);
    Ok(response)
}

/// A read's error; a refusal is [`ServerError::Hidden`], answered as if the record were missing.
pub(crate) fn hide_refusal(error: RecordError) -> ServerError {
    match error {
        RecordError::Refused(_) => ServerError::Hidden(error),
        other => ServerError::Records(other),
    }
}

/// The page size asked for: [`DEFAULT_LIMIT`] when none, refused outside 1 to [`MAX_LIMIT`].
pub(crate) fn page_limit(asked: Option<u32>) -> Result<u32, ServerError> {
    match asked {
        None => Ok(DEFAULT_LIMIT),
        Some(limit) if (1..=MAX_LIMIT).contains(&limit) => Ok(limit),
        Some(_) => Err(ServerError::BadRequest("The limit must be from 1 to 100.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_defaults_to_20_and_is_refused_outside_1_to_100() {
        assert_eq!(page_limit(None).unwrap(), 20);
        assert_eq!(page_limit(Some(1)).unwrap(), 1);
        assert_eq!(page_limit(Some(100)).unwrap(), 100);
        assert!(page_limit(Some(0)).is_err());
        assert!(page_limit(Some(101)).is_err());
    }

    #[test]
    fn the_bad_query_text_names_the_filters_length_the_api_reads() {
        const KIB: usize = 1024;
        let length = format!("{} KiB", erpcraft_api::MAX_FILTERS_LENGTH / KIB);
        assert!(BAD_LIST_QUERY.contains(&length), "{BAD_LIST_QUERY}");
    }
}
