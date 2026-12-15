// SPDX-License-Identifier: AGPL-3.0-only
//! [`RecordContext`]: what every record handler starts from, read from the request in one
//! place: its id, the principal the gate authenticated, the agent key it came through (if any),
//! the matched route's target, the record the path names, and the method and path the
//! idempotency hash covers.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{FromRequestParts, MatchedPath, Path};
use axum::http::Method;
use axum::http::request::Parts;
use axum::response::Response;
use erpcraft_auth::{AgentKey, AgentKeyId, Principal};
use erpcraft_meta::ItemKey;
use erpcraft_records::Key;

use super::table::RouteTarget;
use crate::app::AppState;
use crate::edge::RequestId;
use crate::respond::{ServerError, error_response};

/// The path parameter of a record named by name.
const NAME_PARAM: &str = "name";

/// The path parameter of a record named by id.
const ID_PARAM: &str = "id";

/// The record a path names, owned so it outlives the request's parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordKey {
    /// A collection path: no one record.
    Collection,
    /// By name, as given in the path (percent-decoded).
    Name(String),
    /// By numeric id.
    Id(i64),
    /// The tenant's one record of a single record type.
    Single,
}

impl RecordKey {
    /// The store's key, or `None` for a collection path.
    pub(crate) fn as_key(&self) -> Option<Key<'_>> {
        match self {
            Self::Collection => None,
            Self::Name(name) => Some(Key::Name(name)),
            Self::Id(id) => Some(Key::Id(*id)),
            Self::Single => Some(Key::Single),
        }
    }
}

/// What a record handler knows about its request.
#[derive(Debug)]
pub(crate) struct RecordContext {
    /// The request's id.
    pub(crate) request_id: RequestId,
    /// Who asks, as the gate authenticated them.
    pub(crate) principal: Principal,
    /// The agent key the request came through, from the [`AgentKey`] in its extensions; `None` for
    /// every ordinary request. The audit row of a change names it.
    pub(crate) agent: Option<AgentKeyId>,
    /// What the matched path serves.
    pub(crate) target: Arc<RouteTarget>,
    /// The record the path names.
    pub(crate) key: RecordKey,
    /// The request's method.
    pub(crate) method: Method,
    /// The request's path and query as sent.
    pub(crate) path: String,
}

impl FromRequestParts<AppState> for RecordContext {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        let request_id = RequestId::of(&parts.extensions);
        match read(parts, state).await {
            Ok((principal, target, key)) => Ok(Self {
                request_id,
                principal,
                agent: parts.extensions.get::<AgentKey>().map(|key| key.id),
                target,
                key,
                method: parts.method.clone(),
                path: parts.uri.path_and_query().map_or_else(
                    || parts.uri.path().to_owned(),
                    |path_and_query| path_and_query.as_str().to_owned(),
                ),
            }),
            Err(error) => Err(error_response(&error, &request_id)),
        }
    }
}

async fn read(
    parts: &mut Parts,
    state: &AppState,
) -> Result<(Principal, Arc<RouteTarget>, RecordKey), ServerError> {
    let principal =
        parts.extensions.get::<Principal>().copied().ok_or(ServerError::Unauthenticated)?;
    let matched = parts
        .extensions
        .get::<MatchedPath>()
        .ok_or(ServerError::Internal("a record route was reached without its matched path"))?;
    let target = state
        .routes()
        .get(matched.as_str())
        .cloned()
        .ok_or(ServerError::Internal("a mounted path is not in the route table"))?;
    let key = record_key(parts, state, target.item_key).await?;
    Ok((principal, target, key))
}

async fn record_key(
    parts: &mut Parts,
    state: &AppState,
    item_key: Option<ItemKey>,
) -> Result<RecordKey, ServerError> {
    let param = match item_key {
        None => return Ok(RecordKey::Collection),
        Some(ItemKey::Single) => return Ok(RecordKey::Single),
        Some(ItemKey::Name) => NAME_PARAM,
        Some(ItemKey::Id) => ID_PARAM,
    };
    let Path(mut params) = Path::<HashMap<String, String>>::from_request_parts(parts, state)
        .await
        .map_err(|source| ServerError::malformed("The path could not be read.", source))?;
    let value =
        params.remove(param).ok_or(ServerError::Internal("a record path lacks its parameter"))?;
    if param == NAME_PARAM {
        return Ok(RecordKey::Name(value));
    }
    value.parse::<i64>().map(RecordKey::Id).map_err(|source| {
        ServerError::malformed("The id in the path is not a whole number.", source)
    })
}
