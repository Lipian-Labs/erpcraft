// SPDX-License-Identifier: AGPL-3.0-only
//! [`FileContext`]: what every attachment route starts from, read from the request in one place
//! (its id, the principal the record gate authenticated, the matched path, the method and the
//! path and query the idempotency hash covers, and the headers); the record an attachments path
//! names ([`RecordPath`]); and that record's id, found as the record routes find it.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{FromRequestParts, MatchedPath, Path};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method};
use axum::response::Response;
use erpcraft_auth::Principal;
use erpcraft_meta::ItemKey;
use erpcraft_records::{Key, RecordError, Scope};
use sqlx::PgConnection;

use super::paths::record_path_of;
use super::service::Attachments;
use crate::app::AppState;
use crate::edge::RequestId;
use crate::records::RouteTarget;
use crate::respond::{ServerError, error_response};

/// The text of a path that can't be read.
const BAD_PATH: &str = "The path could not be read.";

/// The text of an id in the path that is not a whole number.
const BAD_ID: &str = "The id in the path is not a whole number.";

/// The path parameter of a record named by name.
const NAME_PARAM: &str = "name";

/// The path parameter of a record named by id.
const ID_PARAM: &str = "id";

/// What an attachment route knows about its request.
#[derive(Debug)]
pub(crate) struct FileContext {
    /// The request's id.
    pub(crate) request_id: RequestId,
    /// Who asks, as the record gate authenticated them.
    pub(crate) principal: Principal,
    /// The path template the request matched.
    pub(crate) matched: String,
    /// The request's method.
    pub(crate) method: Method,
    /// The request's path and query as sent.
    pub(crate) path: String,
    /// The request's headers.
    pub(crate) headers: HeaderMap,
}

impl FromRequestParts<AppState> for FileContext {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &AppState) -> Result<Self, Response> {
        let request_id = RequestId::of(&parts.extensions);
        match read(parts) {
            Ok((principal, matched)) => Ok(Self {
                request_id,
                principal,
                matched,
                method: parts.method.clone(),
                path: parts.uri.path_and_query().map_or_else(
                    || parts.uri.path().to_owned(),
                    |path_and_query| path_and_query.as_str().to_owned(),
                ),
                headers: parts.headers.clone(),
            }),
            Err(error) => Err(error_response(&error, &request_id)),
        }
    }
}

/// The principal and the matched path template from the request's extensions.
fn read(parts: &Parts) -> Result<(Principal, String), ServerError> {
    let principal =
        parts.extensions.get::<Principal>().copied().ok_or(ServerError::Unauthenticated)?;
    let matched = parts
        .extensions
        .get::<MatchedPath>()
        .ok_or(ServerError::Internal("an attachment route was reached without its matched path"))?;
    Ok((principal, matched.as_str().to_owned()))
}

/// How an attachments path names its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathKey {
    /// By name, as given in the path (percent-decoded).
    Name(String),
    /// By numeric id.
    Id(i64),
}

/// The record an attachments path names: its record path's target, and the name or id.
#[derive(Debug)]
pub(crate) struct RecordPath {
    /// What the record's own path serves (its record type among it).
    pub(crate) target: Arc<RouteTarget>,
    /// The record's name or id.
    pub(crate) key: PathKey,
}

/// The attachment service, or [`ServerError::AttachmentsNotConfigured`] without one.
///
/// # Errors
/// [`ServerError::AttachmentsNotConfigured`].
pub(crate) fn attachments(state: &AppState) -> Result<&Attachments, ServerError> {
    state.attachments().ok_or(ServerError::AttachmentsNotConfigured)
}

/// The record the matched attachments path names, from its path parameters.
///
/// # Errors
/// [`ServerError::Malformed`] for a path or an id that can't be read.
pub(crate) fn record_path(
    state: &AppState,
    context: &FileContext,
    params: Result<Path<HashMap<String, String>>, PathRejection>,
) -> Result<RecordPath, ServerError> {
    let target = record_path_of(&context.matched)
        .and_then(|path| state.routes().get(path))
        .cloned()
        .ok_or(ServerError::Internal("an attachments path has no record path"))?;
    let Path(mut params) = params.map_err(|source| ServerError::malformed(BAD_PATH, source))?;
    let missing = || ServerError::Internal("an attachments path lacks its record's parameter");
    let key = match target.item_key {
        Some(ItemKey::Name) => PathKey::Name(params.remove(NAME_PARAM).ok_or_else(missing)?),
        Some(ItemKey::Id) => {
            let text = params.remove(ID_PARAM).ok_or_else(missing)?;
            PathKey::Id(text.parse().map_err(|source| ServerError::malformed(BAD_ID, source))?)
        }
        Some(ItemKey::Single) | None => {
            return Err(ServerError::Internal("attachments were mounted on no one record's path"));
        }
    };
    Ok(RecordPath { target, key })
}

/// The id a file's path gives.
///
/// # Errors
/// [`ServerError::Malformed`] when it is not a whole number.
pub(crate) fn file_id(id: Result<Path<i64>, PathRejection>) -> Result<i64, ServerError> {
    let Path(id) = id.map_err(|source| ServerError::malformed(BAD_ID, source))?;
    Ok(id)
}

/// The id of `record`, on `conn`: as given, or the id of the record by that name, read through the
/// record store as `principal`, so a record they may not read is answered as a missing one.
///
/// # Errors
/// [`ServerError::Hidden`] for a record the user may not read, [`ServerError::Records`] for a
/// missing one or the failure underneath.
pub(crate) async fn record_id(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, record): (Principal, &RecordPath),
) -> Result<i64, ServerError> {
    let name = match &record.key {
        PathKey::Id(id) => return Ok(*id),
        PathKey::Name(name) => name,
    };
    let scope = Scope { principal, agent: None, record_type: &record.target.record_type };
    match state.records().read(conn, scope, Key::Name(name)).await {
        Ok(stored) => stored.id.ok_or(ServerError::Internal("a record read by name has no id")),
        Err(refusal @ RecordError::Refused(_)) => Err(ServerError::Hidden(refusal)),
        Err(other) => Err(ServerError::Records(other)),
    }
}
