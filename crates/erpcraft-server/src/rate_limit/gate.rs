// SPDX-License-Identifier: AGPL-3.0-only
//! The two gates in front of the API's routes:
//!
//! - [`record_gate`], on every record route: authenticates the request (a refused credential
//!   counts against the client address, and is refused as `UNAUTHENTICATED` or, past the address
//!   limit, `RATE_LIMITED`; a session the tenant's two-factor rule holds back is refused as
//!   `SECOND_FACTOR_SETUP_REQUIRED` on every route but the two-factor ones, counted nowhere), then
//!   counts it against its principal and, for a write, against the principal's writes, and hands
//!   the principal to the handler.
//! - [`address_gate`], on the sign-in routes: counts the request against the client address.
//!
//! Every response through a gate carries the `X-RateLimit-*` headers of its tightest bucket.
//! The client address is [`ClientAddress`]: the peer, or behind a trusted proxy the address
//! `X-Forwarded-For` names.

use std::net::IpAddr;

use axum::extract::{Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::Response;
use erpcraft_auth::Principal;

use super::counter::{Bucket, RateStatus, hit};
use crate::app::AppState;
use crate::auth::{Route, authenticate, is_refused_credential};
use crate::edge::{ClientAddress, RequestId};
use crate::respond::{ServerError, error_response};

/// The gate of the record routes: authentication, then the principal's limits.
pub(crate) async fn record_gate(
    State(state): State<AppState>,
    ClientAddress(client): ClientAddress,
    mut request: Request,
    next: Next,
) -> Response {
    let request_id = RequestId::of(request.extensions());
    let route = Route::of(request.extensions());
    let principal = match authenticate(&state, (request.headers(), route)).await {
        Ok(principal) => principal,
        Err(error) if is_refused_credential(&error) => {
            return refuse_by_address(&state, (client, &request_id), &error).await;
        }
        Err(error) => return error_response(&error, &request_id),
    };
    let status = match count_principal(&state, (principal, request.method()), &request_id).await {
        Ok(status) => status,
        Err(refusal) => return *refusal,
    };
    request.extensions_mut().insert(principal);
    let mut response = next.run(request).await;
    status.write_headers(response.headers_mut());
    response
}

/// The gate of the sign-in routes: the client address's limit.
pub(crate) async fn address_gate(
    State(state): State<AppState>,
    ClientAddress(client): ClientAddress,
    request: Request,
    next: Next,
) -> Response {
    let request_id = RequestId::of(request.extensions());
    let status = match count(&state, Bucket::Address(client), &request_id).await {
        Ok(status) => status,
        Err(refusal) => return *refusal,
    };
    let mut response = next.run(request).await;
    status.write_headers(response.headers_mut());
    response
}

/// Counts a request with refused credentials against its address, and refuses it.
pub(crate) async fn refuse_by_address(
    state: &AppState,
    (client, request_id): (IpAddr, &RequestId),
    refusal: &ServerError,
) -> Response {
    match count(state, Bucket::Address(client), request_id).await {
        Ok(status) => {
            let mut response = error_response(refusal, request_id);
            status.write_headers(response.headers_mut());
            response
        }
        Err(limited) => *limited,
    }
}

/// Counts one request in `bucket`: the bucket's state when the request is within its limit.
///
/// # Errors
/// The response to answer with instead: `RATE_LIMITED` over the limit, or the database's failure.
pub(crate) async fn count(
    state: &AppState,
    bucket: Bucket,
    request_id: &RequestId,
) -> Result<RateStatus, Box<Response>> {
    let status = step(state, bucket, request_id).await?;
    if status.allowed() { Ok(status) } else { Err(Box::new(limited(status, request_id))) }
}

/// Counts one request in `bucket`: the bucket's state, over its limit or not, for a caller that
/// reports the state as well as refusing by it.
///
/// # Errors
/// The response to answer with if the database failed.
pub(crate) async fn step(
    state: &AppState,
    bucket: Bucket,
    request_id: &RequestId,
) -> Result<RateStatus, Box<Response>> {
    hit(state.pool(), bucket, &state.config().rate_limits)
        .await
        .map_err(|error| Box::new(error_response(&ServerError::Database(error), request_id)))
}

/// Counts a request against its principal and, for a write, against the principal's writes; the
/// tighter of the two states. Writes are not counted once the principal is over its overall
/// limit.
async fn count_principal(
    state: &AppState,
    (principal, method): (Principal, &Method),
    request_id: &RequestId,
) -> Result<RateStatus, Box<Response>> {
    let overall = count(state, Bucket::Principal(principal), request_id).await?;
    if !is_write(method) {
        return Ok(overall);
    }
    let writes = count(state, Bucket::Writes(principal), request_id).await?;
    Ok(overall.tighter(writes))
}

/// The refusal of a request over the limit `status` tells of.
pub(crate) fn limited(status: RateStatus, request_id: &RequestId) -> Response {
    let error = ServerError::RateLimited { retry_after_secs: status.reset_secs };
    let mut response = error_response(&error, request_id);
    status.write_headers(response.headers_mut());
    response
}

/// `true` for the methods that change something.
pub(crate) fn is_write(method: &Method) -> bool {
    matches!(*method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_put_patch_and_delete_are_writes() {
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            assert!(is_write(&method), "{method}");
        }
        for method in [Method::GET, Method::HEAD, Method::OPTIONS] {
            assert!(!is_write(&method), "{method}");
        }
    }
}
