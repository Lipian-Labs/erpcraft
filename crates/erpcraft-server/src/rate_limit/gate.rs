// SPDX-License-Identifier: AGPL-3.0-only
//! The two gates in front of the API's routes:
//!
//! - [`record_gate`], on every record route: authenticates the request (a refused credential
//!   counts against the client address, and is refused as `UNAUTHENTICATED` or, past the address
//!   limit, `RATE_LIMITED`), then counts it against its principal and, for a write, against the
//!   principal's writes, and hands the principal to the handler.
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
use crate::auth::{authenticate, is_refused_credential};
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
    let principal = match authenticate(&state, request.headers()).await {
        Ok(principal) => principal,
        Err(error) if is_refused_credential(&error) => {
            return refuse_by_address(&state, (client, &request_id), &error).await;
        }
        Err(error) => return error_response(&error, &request_id),
    };
    let status = match principal_status(&state, principal, request.method()).await {
        Ok(status) => status,
        Err(error) => return error_response(&ServerError::Database(error), &request_id),
    };
    if !status.allowed() {
        return limited(status, &request_id);
    }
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
    let limits = &state.config().rate_limits;
    let status = match hit(state.pool(), Bucket::Address(client), limits).await {
        Ok(status) => status,
        Err(error) => return error_response(&ServerError::Database(error), &request_id),
    };
    if !status.allowed() {
        return limited(status, &request_id);
    }
    let mut response = next.run(request).await;
    status.write_headers(response.headers_mut());
    response
}

/// Counts a request with refused credentials against its address, and refuses it.
async fn refuse_by_address(
    state: &AppState,
    (client, request_id): (IpAddr, &RequestId),
    refusal: &ServerError,
) -> Response {
    let limits = &state.config().rate_limits;
    match hit(state.pool(), Bucket::Address(client), limits).await {
        Ok(status) if !status.allowed() => limited(status, request_id),
        Ok(status) => {
            let mut response = error_response(refusal, request_id);
            status.write_headers(response.headers_mut());
            response
        }
        Err(error) => error_response(&ServerError::Database(error), request_id),
    }
}

/// Counts a request against its principal and, for a write, against the principal's writes.
/// Writes are not counted once the principal is over its overall limit.
async fn principal_status(
    state: &AppState,
    principal: Principal,
    method: &Method,
) -> Result<RateStatus, sqlx::Error> {
    let limits = &state.config().rate_limits;
    let overall = hit(state.pool(), Bucket::Principal(principal), limits).await?;
    if !overall.allowed() || !is_write(method) {
        return Ok(overall);
    }
    let writes = hit(state.pool(), Bucket::Writes(principal), limits).await?;
    Ok(overall.tighter(writes))
}

fn limited(status: RateStatus, request_id: &RequestId) -> Response {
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
