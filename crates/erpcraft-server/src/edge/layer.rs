// SPDX-License-Identifier: AGPL-3.0-only
//! The outermost layer, which every request passes through: it gives the request its id, stops
//! it at the request timeout, rewrites any response not already an envelope (Axum's own 404, 405
//! and extractor rejections, a caught panic's 500) into one, and adds the request id and the
//! security headers to every response.

use std::any::Any;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use erpcraft_api::REQUEST_ID_HEADER;

use super::request_id::RequestId;
use crate::app::AppState;
use crate::respond::{Enveloped, ServerError, error_response};

/// Responses are never to be sniffed as another type than they say.
const NO_SNIFF: &str = "nosniff";

/// Responses carry tokens and records: never cached by a browser or a proxy.
const NO_STORE: &str = "no-store";

/// Responses are never shown inside a frame.
const DENY_FRAMES: &str = "DENY";

/// The edge layer: request id, timeout, envelope for everything, response headers.
pub(crate) async fn edge(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let request_id = RequestId::from_headers(request.headers());
    request.extensions_mut().insert(request_id.clone());
    let timeout = state.config().request_timeout;
    let mut response = match tokio::time::timeout(timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_elapsed) => error_response(&ServerError::Timeout, &request_id),
    };
    response = as_envelope(response, &request_id);
    add_headers(response.headers_mut(), &request_id);
    response
}

/// `response` as it is, unless it is a failure that is not marked [`Enveloped`]: then the
/// envelope of the error its status means.
pub(crate) fn as_envelope(response: Response, request_id: &RequestId) -> Response {
    if response.extensions().get::<Enveloped>().is_none() && is_failure(response.status()) {
        return rewrite(&response, request_id);
    }
    response
}

/// A caught panic: logged here, and answered with a bare 500 that [`edge`] turns into an
/// envelope carrying the request id.
pub(crate) fn panic_response(panic: Box<dyn Any + Send + 'static>) -> Response {
    let message = panic
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    tracing::error!(panic = %message, "a request handler panicked");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

fn is_failure(status: StatusCode) -> bool {
    status.is_client_error() || status.is_server_error()
}

/// `response`, which is not an envelope, as the envelope of the error its status means. Keeps
/// the `Allow` header of a 405.
fn rewrite(response: &Response, request_id: &RequestId) -> Response {
    let mut rewritten = error_response(&error_for_status(response.status()), request_id);
    if let Some(allow) = response.headers().get(header::ALLOW) {
        rewritten.headers_mut().insert(header::ALLOW, allow.clone());
    }
    rewritten
}

/// The error a bare response with `status` stands for.
fn error_for_status(status: StatusCode) -> ServerError {
    match status {
        StatusCode::NOT_FOUND => ServerError::NotFound,
        StatusCode::METHOD_NOT_ALLOWED => ServerError::MethodNotAllowed,
        StatusCode::PAYLOAD_TOO_LARGE => ServerError::PayloadTooLarge,
        StatusCode::REQUEST_TIMEOUT => ServerError::Timeout,
        status if status.is_server_error() => {
            ServerError::Internal("a layer answered with a server error")
        }
        _ => ServerError::BadRequest(
            "The request could not be read. Check its headers, path, query and body.",
        ),
    }
}

fn add_headers(headers: &mut HeaderMap, request_id: &RequestId) {
    if let Ok(value) = HeaderValue::from_str(request_id.as_str()) {
        headers.insert(REQUEST_ID_HEADER, value);
    }
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static(NO_SNIFF));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static(DENY_FRAMES));
}

#[cfg(test)]
mod tests {
    use erpcraft_api::ErrorCode;

    use super::*;

    #[test]
    fn bare_statuses_become_their_errors() {
        for (status, expected) in [
            (StatusCode::NOT_FOUND, ErrorCode::NotFound),
            (StatusCode::METHOD_NOT_ALLOWED, ErrorCode::MethodNotAllowed),
            (StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::PayloadTooLarge),
            (StatusCode::UNSUPPORTED_MEDIA_TYPE, ErrorCode::BadRequest),
            (StatusCode::UNPROCESSABLE_ENTITY, ErrorCode::BadRequest),
            (StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::Internal),
        ] {
            let rewritten = rewrite(&status.into_response(), &RequestId::fresh());
            assert_eq!(rewritten.status().as_u16(), expected.status(), "{status}");
            assert!(rewritten.extensions().get::<Enveloped>().is_some());
        }
    }

    #[test]
    fn a_405_keeps_its_allow_header() {
        let mut bare = StatusCode::METHOD_NOT_ALLOWED.into_response();
        bare.headers_mut().insert(header::ALLOW, HeaderValue::from_static("GET,PUT"));
        let rewritten = rewrite(&bare, &RequestId::fresh());
        assert_eq!(rewritten.headers().get(header::ALLOW).unwrap(), "GET,PUT");
    }
}
