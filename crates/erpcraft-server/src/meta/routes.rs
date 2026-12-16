// SPDX-License-Identifier: AGPL-3.0-only
//! The two routes the UI draws its generic screens from, behind the record gate
//! (authentication and the principal's limit):
//!
//! - `GET /api/v1/meta/record-types`: the standalone and single record types the caller has any
//!   right on, by name, each with its label, route segment, kind and the caller's rights. Not
//!   paged: the schema bounds it.
//! - `GET /api/v1/meta/record-types/{name}`: one record type's list and form views, the caller's
//!   rights and each field's access. A record type the caller has no right on, a child record
//!   type and a name no record type has are answered alike (`404 NOT_FOUND`, "No such record
//!   type."), after the same queries, so the answer says nothing about what a tenant's rules
//!   grant. The names themselves are no secret: a description names its links' record types.
//!
//! Both read the caller's roles and the tenant's rules for every record type in one
//! `REPEATABLE READ, READ ONLY` transaction (`erpcraft_permissions::record_type_rights`, three
//! queries); nothing from the request reaches the SQL.

use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::Response;
use axum::routing::get;
use erpcraft_api::{RECORD_TYPES_PATH, RecordTypeSummary};
use erpcraft_auth::Principal;
use erpcraft_core::permissions::TypeRights;
use erpcraft_meta::RecordType;

use super::describe::{description, route_segments, summary};
use crate::app::AppState;
use crate::db::begin_read_only;
use crate::edge::RequestId;
use crate::respond::{ServerError, error_response, ok_response};

/// The status of both routes' answers.
const META_STATUS: StatusCode = StatusCode::OK;

/// The meta routes, to mount behind the record gate.
pub(crate) fn meta_routes() -> Router<AppState> {
    Router::new()
        .route(RECORD_TYPES_PATH, get(list_record_types))
        .route(&format!("{RECORD_TYPES_PATH}/{{name}}"), get(describe_record_type))
}

/// What both handlers start from: the request's id and the principal the gate authenticated.
#[derive(Debug)]
struct MetaContext {
    request_id: RequestId,
    principal: Principal,
}

impl FromRequestParts<AppState> for MetaContext {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &AppState) -> Result<Self, Response> {
        let request_id = RequestId::of(&parts.extensions);
        match parts.extensions.get::<Principal>().copied() {
            Some(principal) => Ok(Self { request_id, principal }),
            None => Err(error_response(&ServerError::Unauthenticated, &request_id)),
        }
    }
}

/// `GET /api/v1/meta/record-types`.
async fn list_record_types(State(state): State<AppState>, context: MetaContext) -> Response {
    match listed(&state, &context).await {
        Ok(response) => response,
        Err(error) => error_response(&error, &context.request_id),
    }
}

/// `GET /api/v1/meta/record-types/{name}`.
async fn describe_record_type(
    State(state): State<AppState>,
    context: MetaContext,
    name: Result<Path<String>, PathRejection>,
) -> Response {
    match described(&state, &context, name).await {
        Ok(response) => response,
        Err(error) => error_response(&error, &context.request_id),
    }
}

async fn listed(state: &AppState, context: &MetaContext) -> Result<Response, ServerError> {
    let rights = rights_of(state, context.principal).await?;
    let segments = route_segments(state.records().schema())?;
    let mut summaries = rights
        .into_iter()
        .filter(|(_, rights)| !rights.granted.is_empty())
        .map(|(record_type, rights)| summary(record_type, rights, &segments))
        .collect::<Result<Vec<RecordTypeSummary>, _>>()?;
    summaries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(ok_response(META_STATUS, summaries, &context.request_id))
}

async fn described(
    state: &AppState,
    context: &MetaContext,
    name: Result<Path<String>, PathRejection>,
) -> Result<Response, ServerError> {
    let Path(name) =
        name.map_err(|source| ServerError::malformed("The path could not be read.", source))?;
    // The rights of every record type, whatever the name, so an unknown name costs the same
    // queries as a forbidden one.
    let rights = rights_of(state, context.principal).await?;
    let found = rights
        .into_iter()
        .find(|(record_type, rights)| record_type.name == name && !rights.granted.is_empty())
        .ok_or(ServerError::NoSuchRecordType)?;
    let schema = state.records().schema();
    let segments = route_segments(schema)?;
    let described = description(schema, found, &segments)?;
    Ok(ok_response(META_STATUS, described, &context.request_id))
}

/// The caller's rights on every standalone and single record type, read in one read-only
/// transaction.
async fn rights_of(
    state: &AppState,
    principal: Principal,
) -> Result<Vec<(&RecordType, TypeRights)>, ServerError> {
    let schema = state.records().schema();
    let mut tx =
        begin_read_only(state.pool(), principal.tenant_id).await.map_err(ServerError::Database)?;
    let rights = erpcraft_permissions::record_type_rights(&mut tx, schema, principal)
        .await
        .map_err(ServerError::Permissions)?;
    tx.commit().await.map_err(ServerError::Database)?;
    Ok(rights)
}
