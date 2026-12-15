// SPDX-License-Identifier: AGPL-3.0-only
//! The two gates of the agents' endpoint, made of the same counting and refusing as the record
//! routes' gate (`crate::rate_limit`):
//!
//! - [`mcp_gate`], on `/mcp`: an agent key or nothing. A refused credential counts against the
//!   client address; a good one counts the request against the key's user, so an agent shares its
//!   user's limit and gets none of its own. It puts the [`Principal`] and the [`AgentKey`] in the
//!   request's extensions, which nothing from the network can set, and takes the key out of the
//!   headers, so no code past it, the MCP library included, ever holds the secret.
//! - [`agent_gate`], on the inner router the tools call: takes both from the extensions, and
//!   refuses a write by a key that may only read.
//!
//! A write is counted between the two, by [`count_write`], before the record type it names is
//! looked up: counted on the inner router, only a write to a record type that exists would be,
//! and the limit would tell a hidden record type from one that does not exist.

use std::sync::{Arc, OnceLock};

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use erpcraft_auth::{AgentKey, Principal};

use crate::app::AppState;
use crate::auth::{authenticate_agent, is_refused_credential};
use crate::edge::{ClientAddress, RequestId};
use crate::rate_limit::{Bucket, RateStatus, count, is_write, limited, refuse_by_address, step};
use crate::respond::{AgentRefusal, Enveloped, ServerError, error_response};

/// The scheme a refused caller should sign in with.
const BEARER_CHALLENGE: HeaderValue = HeaderValue::from_static("Bearer");

/// Where [`count_write`] leaves the state of the user's writes for [`mcp_gate`], which made it
/// for this one HTTP request and writes the response's headers. Empty when nothing was written.
#[derive(Clone, Default)]
pub(super) struct WriteCount(Arc<OnceLock<RateStatus>>);

/// The gate of `/mcp`. The response carries the `X-RateLimit-*` headers of the tighter of the
/// user's limits, as on the record routes.
///
/// The library's own answers below 500 (a `202`, a `4xx` with a JSON-RPC body, the `405` of a
/// `GET`) are what the specification asks for, so they are marked to pass the edge layer as they
/// are; a `5xx` of the library is left for it to rewrite, as its text names internals.
pub(super) async fn mcp_gate(
    State(state): State<AppState>,
    ClientAddress(client): ClientAddress,
    mut request: Request,
    next: Next,
) -> Response {
    let request_id = RequestId::of(request.extensions());
    let (principal, key) = match authenticate_agent(&state, request.headers()).await {
        Ok(agent) => agent,
        Err(error) if is_refused_credential(&error) => {
            return challenged(refuse_by_address(&state, (client, &request_id), &error).await);
        }
        Err(error) => return error_response(&error, &request_id),
    };
    let status = match count(&state, Bucket::Principal(principal), &request_id).await {
        Ok(status) => status,
        Err(refusal) => return *refusal,
    };
    request.headers_mut().remove(header::AUTHORIZATION);
    request.extensions_mut().insert(principal);
    request.extensions_mut().insert(key);
    let writes = WriteCount::default();
    request.extensions_mut().insert(writes.clone());
    let mut response = next.run(request).await;
    let tightest = writes.0.get().map_or(status, |writes| status.tighter(*writes));
    tightest.write_headers(response.headers_mut());
    if !response.status().is_server_error() {
        response.extensions_mut().insert(Enveloped);
    }
    response
}

/// Counts a write of `principal` against the user's writes, and leaves their state in `writes`.
///
/// # Errors
/// The response to answer with instead: `RATE_LIMITED` over the limit, or the database's failure.
pub(super) async fn count_write(
    state: &AppState,
    (principal, writes): (Principal, &WriteCount),
    request_id: &RequestId,
) -> Result<(), Box<Response>> {
    let status = step(state, Bucket::Writes(principal), request_id).await?;
    // One HTTP request carries one tool call, so there is nothing to overwrite.
    let _ = writes.0.set(status);
    if status.allowed() { Ok(()) } else { Err(Box::new(limited(status, request_id))) }
}

/// The gate of the inner router.
pub(super) async fn agent_gate(request: Request, next: Next) -> Response {
    let request_id = RequestId::of(request.extensions());
    let principal = request.extensions().get::<Principal>();
    let key = request.extensions().get::<AgentKey>();
    let (Some(_), Some(key)) = (principal, key) else {
        let refusal = ServerError::Agent(AgentRefusal::KeyRequired(None));
        return error_response(&refusal, &request_id);
    };
    if is_write(request.method()) && !key.may_write {
        return error_response(&ServerError::Agent(AgentRefusal::ReadOnlyKey), &request_id);
    }
    next.run(request).await
}

/// `response` with `WWW-Authenticate` if it is a `401`, which must carry one; a `429` is not.
fn challenged(mut response: Response) -> Response {
    if response.status() == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, BEARER_CHALLENGE);
    }
    response
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse;

    use super::*;

    #[test]
    fn only_a_401_is_challenged() {
        let refused = challenged(StatusCode::UNAUTHORIZED.into_response());
        assert_eq!(refused.headers().get(header::WWW_AUTHENTICATE).unwrap(), "Bearer");
        let limited = challenged(StatusCode::TOO_MANY_REQUESTS.into_response());
        assert!(limited.headers().get(header::WWW_AUTHENTICATE).is_none());
    }
}
