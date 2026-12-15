// SPDX-License-Identifier: AGPL-3.0-only
//! From an API response to a tool result. A success is structured content: the API's `data`, the
//! record's version, the paging and the request id. A refusal is a tool error, not a protocol
//! error, with the API's own code, message and details, so the agent reads why and can act on
//! it. What the API says in headers is said here in the result, since an agent sees no headers.

use axum::body::to_bytes;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use erpcraft_api::{ApiError, ETAG_HEADER, Envelope, Meta, RecordVersion};
use rmcp::ErrorData;
use rmcp::model::CallToolResult;
use serde::Serialize;
use serde_json::Value;

use crate::edge::RequestId;
use crate::respond::{ServerError, api_error};

/// What a tool that worked returns. Every key is always there; `null` where it has no meaning.
#[derive(Debug, Serialize)]
struct Success {
    /// The API's `data`; `null` after a delete.
    data: Option<Value>,
    /// The record's version, for the next change; `null` for anything but one record.
    version: Option<RecordVersion>,
    /// The next page's cursor, when there is one.
    cursor: Option<String>,
    /// Whether more follows; `null` for anything but a page.
    has_more: Option<bool>,
    /// The request's id, to find it in the server's log.
    request_id: String,
}

/// What a tool that was refused returns.
#[derive(Debug, Serialize)]
struct Refusal {
    /// The API's own error.
    error: ApiError,
    /// Seconds to wait before another try, when the API says so.
    retry_after_secs: Option<u64>,
    /// The request's id, to find it in the server's log.
    request_id: String,
}

/// The tool result of `response`, an envelope or an empty success.
///
/// # Errors
/// A protocol error if the result can't be written as JSON, which holds only what was JSON.
pub(super) async fn tool_result(
    response: Response,
    request_id: &RequestId,
) -> Result<CallToolResult, ErrorData> {
    let (parts, body) = response.into_parts();
    let envelope = match to_bytes(body, usize::MAX).await {
        Ok(bytes) => read_envelope(parts.status, &bytes, request_id),
        Err(error) => {
            tracing::error!(request_id = request_id.as_str(), %error, "no body from a route");
            unreadable(request_id)
        }
    };
    let written = match envelope.error {
        Some(error) => {
            let retry_after_secs = retry_after(&parts.headers);
            let refusal = Refusal { error, retry_after_secs, request_id: envelope.meta.request_id };
            serde_json::to_value(refusal).map(CallToolResult::structured_error)
        }
        None => serde_json::to_value(Success {
            data: envelope.data,
            version: version(&parts.headers),
            cursor: envelope.meta.cursor,
            has_more: envelope.meta.has_more,
            request_id: envelope.meta.request_id,
        })
        .map(CallToolResult::structured),
    };
    written.map_err(|error| {
        tracing::error!(request_id = request_id.as_str(), %error, "a tool result was not written");
        ErrorData::internal_error("The server failed to write the result.", None)
    })
}

/// The envelope in `bytes`; an empty success (a delete's `204`) is one without data, and
/// anything that is not an envelope is the server's failure.
fn read_envelope(status: StatusCode, bytes: &[u8], request_id: &RequestId) -> Envelope<Value> {
    if bytes.is_empty() && status.is_success() {
        return Envelope { data: None, error: None, meta: Meta::of(request_id.as_str()) };
    }
    serde_json::from_slice(bytes).unwrap_or_else(|error| {
        tracing::error!(request_id = request_id.as_str(), %error, "a route gave no envelope");
        unreadable(request_id)
    })
}

/// The envelope of a response that could not be read; the cause is logged where it is found.
fn unreadable(request_id: &RequestId) -> Envelope<Value> {
    let error = api_error(&ServerError::Internal("a route's response could not be read"));
    Envelope::failed(error, Meta::of(request_id.as_str()))
}

/// The record's version, from `ETag`.
fn version(headers: &HeaderMap) -> Option<RecordVersion> {
    headers.get(ETAG_HEADER)?.to_str().ok().and_then(RecordVersion::from_entity_tag)
}

/// The seconds of `Retry-After`.
fn retry_after(headers: &HeaderMap) -> Option<u64> {
    headers.get(header::RETRY_AFTER)?.to_str().ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse;
    use serde_json::json;

    use super::*;
    use crate::respond::{empty_response, envelope_response, error_response, set_etag};

    async fn result(response: Response, request_id: &RequestId) -> (bool, Value) {
        let result = tool_result(response, request_id).await.unwrap();
        (result.is_error.unwrap(), result.structured_content.unwrap())
    }

    #[tokio::test]
    async fn a_record_comes_with_its_version_and_every_key() {
        let id = RequestId::fresh();
        let envelope = Envelope::ok(json!({ "name": "A" }), Meta::of(id.as_str()));
        let mut response = envelope_response(StatusCode::OK, &envelope);
        set_etag(&mut response, &RecordVersion::new("17").unwrap());
        let expected = json!({
            "data": { "name": "A" }, "version": "17", "cursor": null, "has_more": null,
            "request_id": id.as_str(),
        });
        assert_eq!(result(response, &id).await, (false, expected));
    }

    #[tokio::test]
    async fn a_page_carries_its_cursor() {
        let id = RequestId::fresh();
        let meta = Meta::page(id.as_str(), Some("next".to_owned()));
        let response = envelope_response(StatusCode::OK, &Envelope::ok(json!([1]), meta));
        let (is_error, content) = result(response, &id).await;
        assert!(!is_error);
        assert_eq!((&content["cursor"], &content["has_more"]), (&json!("next"), &json!(true)));
        assert_eq!(content["version"], Value::Null);
    }

    #[tokio::test]
    async fn an_empty_success_has_null_data() {
        let id = RequestId::fresh();
        let (is_error, content) = result(empty_response(StatusCode::NO_CONTENT), &id).await;
        assert!(!is_error);
        assert_eq!((&content["data"], &content["request_id"]), (&Value::Null, &json!(id.as_str())));
    }

    #[tokio::test]
    async fn a_refusal_keeps_the_apis_words_and_says_how_long_to_wait() {
        let id = RequestId::fresh();
        let error = ServerError::RateLimited { retry_after_secs: 9 };
        let (is_error, content) = result(error_response(&error, &id), &id).await;
        assert!(is_error);
        let expected = json!({
            "error": {
                "code": "RATE_LIMITED",
                "message": "Too many requests. Wait for the seconds the Retry-After header gives.",
                "details": [],
            },
            "retry_after_secs": 9,
            "request_id": id.as_str(),
        });
        assert_eq!(content, expected);
    }

    #[tokio::test]
    async fn a_response_that_is_no_envelope_is_the_servers_failure() {
        let id = RequestId::fresh();
        for response in ["SELECT secret".into_response(), StatusCode::NOT_FOUND.into_response()] {
            let (is_error, content) = result(response, &id).await;
            assert!(is_error);
            assert_eq!(content["error"]["code"], json!("INTERNAL"));
            assert!(!content.to_string().contains("secret"));
        }
    }
}
