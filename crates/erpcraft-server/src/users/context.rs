// SPDX-License-Identifier: AGPL-3.0-only
//! [`UserContext`]: what every user route starts from, read from the request in one place: its
//! id, the principal the record gate authenticated, the matched path, the method and path the
//! idempotency hash covers, and the headers (the idempotency key).

use axum::extract::rejection::PathRejection;
use axum::extract::{FromRequestParts, MatchedPath, Path};
use axum::http::{HeaderMap, Method};
use axum::http::request::Parts;
use axum::response::Response;
use erpcraft_auth::Principal;

use crate::app::AppState;
use crate::edge::RequestId;
use crate::respond::{ServerError, error_response};

/// The text of a path whose user name can't be read.
const BAD_PATH: &str = "The path could not be read.";

/// What a user route knows about its request.
#[derive(Debug)]
pub(crate) struct UserContext {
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

impl FromRequestParts<AppState> for UserContext {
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
        .ok_or(ServerError::Internal("a user route was reached without its matched path"))?;
    Ok((principal, matched.as_str().to_owned()))
}

/// The user name a `{name}` route's path gives, percent-decoded.
///
/// # Errors
/// [`ServerError::Malformed`] when the path can't be read.
pub(crate) fn user_name(name: Result<Path<String>, PathRejection>) -> Result<String, ServerError> {
    let Path(name) = name.map_err(|source| ServerError::malformed(BAD_PATH, source))?;
    Ok(name)
}
