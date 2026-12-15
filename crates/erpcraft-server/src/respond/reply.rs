// SPDX-License-Identifier: AGPL-3.0-only
//! Building responses: every body is an `Envelope`, written here, and marked so the edge layer
//! knows it needs no rewriting. An error is logged here, once, with its request id and cause.

use std::error::Error;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use erpcraft_api::{ApiError, Envelope, ErrorCode, Meta, RecordVersion};
use serde::Serialize;

use super::error::ServerError;
use super::map::api_error;
use crate::edge::RequestId;

/// Marks a response whose body is already an envelope.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Enveloped;

/// The body sent when even an error envelope can't be written (it never fails in practice:
/// the envelope holds only strings and numbers).
const LAST_RESORT_BODY: &str = concat!(
    r#"{"data":null,"error":{"code":"INTERNAL","message":"The server failed.","details":[]},"#,
    r#""meta":{"request_id":"","cursor":null,"has_more":null}}"#
);

/// `envelope` as a JSON response with `status`.
pub(crate) fn envelope_response<T: Serialize>(
    status: StatusCode,
    envelope: &Envelope<T>,
) -> Response {
    match serde_json::to_vec(envelope) {
        Ok(body) => json_bytes(status, body),
        Err(error) => {
            tracing::error!(error = %error, "a response envelope could not be written");
            json_bytes(StatusCode::INTERNAL_SERVER_ERROR, LAST_RESORT_BODY.as_bytes().to_vec())
        }
    }
}

/// `data` in a successful envelope with `status`.
pub(crate) fn ok_response<T: Serialize>(
    status: StatusCode,
    data: T,
    request_id: &RequestId,
) -> Response {
    envelope_response(status, &Envelope::ok(data, Meta::of(request_id.as_str())))
}

/// Sets `response`'s `ETag` to `version` as a strong entity tag. A version is visible ASCII by
/// construction, so the header value is always valid; were it not, the header is left out and
/// the failure logged, and the client's next write simply carries no `If-Match`.
pub(crate) fn set_etag(response: &mut Response, version: &RecordVersion) {
    match HeaderValue::try_from(version.to_entity_tag()) {
        Ok(value) => {
            response.headers_mut().insert(header::ETAG, value);
        }
        Err(error) => tracing::error!(error = %error, "a record's version is not a header value"),
    }
}

/// A response with no body (`204 No Content`), marked like an envelope.
pub(crate) fn empty_response(status: StatusCode) -> Response {
    let mut response = status.into_response();
    response.extensions_mut().insert(Enveloped);
    response
}

/// The response for `error`, logged once here: server-side failures at `error` with their whole
/// cause chain, client errors at `debug`.
pub(crate) fn error_response(error: &ServerError, request_id: &RequestId) -> Response {
    let shown = api_error(error);
    log(error, &shown, request_id);
    let status = status_of(shown.code);
    let mut response =
        envelope_response(status, &Envelope::<()>::failed(shown, Meta::of(request_id.as_str())));
    if let Some(seconds) = error.retry_after_secs() {
        response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(seconds));
    }
    response
}

/// The HTTP status of `code`.
pub(crate) fn status_of(code: ErrorCode) -> StatusCode {
    StatusCode::from_u16(code.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

fn json_bytes(status: StatusCode, body: Vec<u8>) -> Response {
    let mut response = (status, body).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response.extensions_mut().insert(Enveloped);
    response
}

fn log(error: &ServerError, shown: &ApiError, request_id: &RequestId) {
    let request_id = request_id.as_str();
    let cause = chain(error);
    if shown.code.status() >= StatusCode::INTERNAL_SERVER_ERROR.as_u16() {
        tracing::error!(request_id, code = ?shown.code, cause = %cause, "request failed");
    } else {
        tracing::debug!(request_id, code = ?shown.code, cause = %cause, "request refused");
    }
}

/// `error` and every source under it, joined by `: `.
pub(crate) fn chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_resort_body_is_an_envelope() {
        let read: Envelope<()> = serde_json::from_str(LAST_RESORT_BODY).unwrap();
        assert_eq!(read.error.map(|error| error.code), Some(ErrorCode::Internal));
    }

    #[test]
    fn the_cause_chain_is_joined_for_the_log() {
        let error = ServerError::Busy(Box::new(ServerError::Database(sqlx::Error::PoolClosed)));
        let text = chain(&error);
        assert!(text.starts_with("every attempt lost a serialization race: a database query"));
    }
}
