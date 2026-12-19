// SPDX-License-Identifier: AGPL-3.0-only
//! Requests and answers as data, with no network: [`Prepared`] is everything one call sends
//! (built once, sent again unchanged on a retry, idempotency key and `If-Match` included), and
//! [`decode`] turns an [`Answer`] into the envelope's data, with the record's version from its
//! `ETag`, or a [`ClientError`].

use erpcraft_api::{
    ApiError, Envelope, ErrorCode, IDEMPOTENCY_KEY_HEADER, IF_MATCH_HEADER, Meta, RecordVersion,
    TENANT_HEADER, encode_tenant_name,
};
use reqwest::Method;
use serde::de::DeserializeOwned;

use crate::credentials::Bearer;
use crate::error::ClientError;
use crate::key::IdempotencyKey;
use crate::media::{FileHeaders, Media};

/// The header the server sets on the answer to a write it had already done for the same key.
pub(crate) const REPLAYED_HEADER: &str = "idempotency-replayed";
/// `204 No Content`: a delete or a sign-out.
const NO_CONTENT: u16 = 204;
/// The range of successful statuses.
const SUCCESS: std::ops::Range<u16> = 200..300;

/// What a request is signed with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Signature {
    /// Nothing: sign-in names its tenant in its body.
    Anonymous,
    /// Only the tenant: a refresh carries its token in its body.
    Tenant(String),
    /// The bearer token and the tenant.
    Bearer(Bearer),
}

/// One call, ready to send as often as retries need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prepared {
    /// The HTTP method.
    pub(crate) method: Method,
    /// The absolute URL.
    pub(crate) url: String,
    /// Every header but the transport's own.
    pub(crate) headers: Vec<(&'static str, String)>,
    /// The body, if any.
    pub(crate) body: Option<Vec<u8>>,
    /// The idempotency key in the headers, for the errors of a failed write.
    pub(crate) key: Option<IdempotencyKey>,
}

/// The parts of a call before it is prepared.
#[derive(Debug, Clone)]
pub(crate) struct Call {
    /// The HTTP method.
    pub(crate) method: Method,
    /// The absolute URL.
    pub(crate) url: String,
    /// What it is signed with.
    pub(crate) signature: Signature,
    /// The body, if any: JSON, or a file's bytes ([`Media::FILE_UPLOAD`]).
    pub(crate) body: Option<Vec<u8>>,
    /// The version a write expects the record to have (`If-Match`); `None` for no check.
    pub(crate) precondition: Option<RecordVersion>,
}

/// `call` with its headers, JSON both ways. A write (any method but `GET`) gets `key` as its
/// idempotency key. The tenant's name goes into [`TENANT_HEADER`] percent-encoded, so any name
/// can be sent.
pub(crate) fn prepare(call: Call, key: Option<IdempotencyKey>) -> Prepared {
    prepare_as(call, key, Media::JSON)
}

/// As [`prepare`], asking for `media.accept` and sending a body as `media.content_type`.
pub(crate) fn prepare_as(call: Call, key: Option<IdempotencyKey>, media: Media) -> Prepared {
    let mut headers = vec![("accept", media.accept.to_owned())];
    match call.signature {
        Signature::Anonymous => {}
        Signature::Tenant(tenant) => headers.push((TENANT_HEADER, encode_tenant_name(&tenant))),
        Signature::Bearer(bearer) => {
            headers.push(("authorization", format!("Bearer {}", bearer.token)));
            headers.push((TENANT_HEADER, encode_tenant_name(&bearer.tenant)));
        }
    }
    if call.body.is_some() {
        headers.push(("content-type", media.content_type.to_owned()));
    }
    if let Some(key) = &key {
        headers.push((IDEMPOTENCY_KEY_HEADER, key.as_str().to_owned()));
    }
    if let Some(version) = &call.precondition {
        headers.push((IF_MATCH_HEADER, version.to_entity_tag()));
    }
    Prepared { method: call.method, url: call.url, headers, body: call.body, key }
}

/// Whether `method` changes something, so it carries an idempotency key.
pub(crate) fn is_write(method: &Method) -> bool {
    *method != Method::GET
}

/// An answer as received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    /// The HTTP status.
    pub(crate) status: u16,
    /// The request id header.
    pub(crate) request_id: Option<String>,
    /// Whether the server replayed an earlier answer for the same idempotency key.
    pub(crate) replayed: bool,
    /// The record's version, from the `ETag` header; `None` without one or for one that is not
    /// a single strong tag.
    pub(crate) version: Option<RecordVersion>,
    /// The body.
    pub(crate) body: Vec<u8>,
    /// The headers that describe a file (a download's type, name and length).
    pub(crate) file: FileHeaders,
    /// The idempotency key the request was sent with.
    pub(crate) key: Option<IdempotencyKey>,
    /// Whether a try of the call, this one or an earlier one, may have applied the write: a
    /// failure decoded from this answer that alone would say it was not applied says it may
    /// have been ([`ClientError::EarlierTryMayHaveApplied`]).
    pub(crate) call_uncertain: bool,
}

/// The data of a successful answer, with what the server said about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reply<T> {
    /// The envelope's data.
    pub(crate) data: T,
    /// The envelope's meta; `None` for an answer with no body.
    pub(crate) meta: Option<Meta>,
    /// Whether the server replayed an earlier answer for the same idempotency key.
    pub(crate) replayed: bool,
    /// The record's version, from the answer's `ETag`.
    pub(crate) version: Option<RecordVersion>,
    /// The idempotency key the request was sent with.
    pub(crate) key: Option<IdempotencyKey>,
}

/// The envelope's data of `answer`.
///
/// # Errors
/// [`ClientError::Api`], [`ClientError::UnknownCode`] or [`ClientError::Http`] for a failed
/// answer, [`ClientError::Decode`] for a successful one that is not an envelope of `T` or has no
/// data.
pub(crate) fn decode<T: DeserializeOwned>(answer: Answer) -> Result<Reply<T>, ClientError> {
    if !SUCCESS.contains(&answer.status) {
        return Err(failure(answer));
    }
    let Answer { status, replayed, version, key, body, .. } = answer;
    let undecoded = |source| ClientError::Decode { status, source, idempotency_key: key.clone() };
    let envelope: Envelope<T> =
        serde_json::from_slice(&body).map_err(|source| undecoded(Some(source)))?;
    let data = envelope.data.ok_or_else(|| undecoded(None))?;
    Ok(Reply { data, meta: Some(envelope.meta), replayed, version, key })
}

/// A successful answer with no data (`204`, or a body that is ignored).
///
/// # Errors
/// [`ClientError::Api`], [`ClientError::UnknownCode`] or [`ClientError::Http`] for a failed
/// answer.
pub(crate) fn decode_empty(answer: Answer) -> Result<Reply<()>, ClientError> {
    if !SUCCESS.contains(&answer.status) {
        return Err(failure(answer));
    }
    let meta = if answer.status == NO_CONTENT {
        None
    } else {
        serde_json::from_slice::<Envelope<serde_json::Value>>(&answer.body)
            .ok()
            .map(|envelope| envelope.meta)
    };
    Ok(Reply {
        data: (),
        meta,
        replayed: answer.replayed,
        version: answer.version,
        key: answer.key,
    })
}

/// A successful answer as it came, its body not an envelope but a file's bytes (a download).
///
/// # Errors
/// [`ClientError::Api`], [`ClientError::UnknownCode`] or [`ClientError::Http`] for a failed
/// answer, read from its error envelope as for [`decode`].
pub(crate) fn decode_content(answer: Answer) -> Result<Answer, ClientError> {
    if SUCCESS.contains(&answer.status) { Ok(answer) } else { Err(failure(answer)) }
}

/// The error of a failed answer: the server's error envelope, or just its status. The request
/// id is the envelope's, else the header's.
fn failure(answer: Answer) -> ClientError {
    let Answer {
        status, request_id: header_id, key: idempotency_key, call_uncertain, body, ..
    } = answer;
    let error = match read_refusal(&body) {
        Some((refusal, request_id)) => {
            let request_id = request_id.or(header_id);
            match refusal {
                Refusal::Known(error) => {
                    ClientError::Api { status, error, request_id, idempotency_key }
                }
                Refusal::Unknown { code, message } => {
                    ClientError::UnknownCode { status, code, message, request_id, idempotency_key }
                }
            }
        }
        None => ClientError::Http { status, request_id: header_id, idempotency_key },
    };
    error.after_uncertain_try(call_uncertain)
}

/// The error a failed answer's body carries.
enum Refusal {
    /// An error whose code this build knows.
    Known(ApiError),
    /// An error whose code this build does not know (a newer server's): its code and message.
    Unknown {
        /// The code as written.
        code: String,
        /// The message as written.
        message: String,
    },
}

/// The error in a failed answer's `body` and the request id in its meta (`None` when absent or
/// empty); `None` for a body that is not an error envelope. Read field by field rather than as
/// a whole [`Envelope`]: an error code this build does not know (from a newer server) would
/// fail the whole envelope and lose the server's message and request id with it.
fn read_refusal(body: &[u8]) -> Option<(Refusal, Option<String>)> {
    let envelope: serde_json::Value = serde_json::from_slice(body).ok()?;
    let error = envelope.get("error").filter(|error| !error.is_null())?;
    let refusal = match serde_json::from_value::<ApiError>(error.clone()) {
        Ok(known) => Refusal::Known(known),
        Err(_) => loose_refusal(error)?,
    };
    let request_id = envelope
        .pointer("/meta/request_id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    Some((refusal, request_id))
}

/// An envelope's `error` that does not read as an [`ApiError`], read loosely: its code and
/// message, the code read as an [`ErrorCode`] when this build knows it (what else failed to
/// read, such as malformed details, is dropped); `None` without a code and a message as text.
fn loose_refusal(error: &serde_json::Value) -> Option<Refusal> {
    let code = error.get("code")?.as_str()?;
    let message = error.get("message")?.as_str()?.to_owned();
    let known = serde_json::from_value::<ErrorCode>(serde_json::Value::from(code));
    Some(match known {
        Ok(code) => Refusal::Known(ApiError::new(code, message)),
        Err(_) => Refusal::Unknown { code: code.to_owned(), message },
    })
}

#[cfg(test)]
mod tests {
    use erpcraft_api::{ErrorDetail, Record};
    use serde_json::json;

    use super::*;

    pub(super) fn answer(status: u16, body: &serde_json::Value) -> Answer {
        let body = serde_json::to_vec(body).unwrap();
        let request_id = Some("header-id".to_owned());
        let key = Some(key());
        Answer {
            status,
            request_id,
            replayed: false,
            version: None,
            body,
            file: FileHeaders::default(),
            key,
            call_uncertain: false,
        }
    }

    pub(super) fn key() -> IdempotencyKey {
        IdempotencyKey::parse("k1").unwrap()
    }

    fn header<'p>(prepared: &'p Prepared, name: &str) -> Option<&'p str> {
        prepared.headers.iter().find(|(key, _)| *key == name).map(|(_, value)| value.as_str())
    }

    #[test]
    fn a_signed_write_carries_the_token_the_tenant_and_its_key() {
        let bearer = Bearer { tenant: "acme".to_owned(), token: "t0k".to_owned() };
        let call = Call {
            method: Method::POST,
            url: "https://erp.example/api/v1/companies".to_owned(),
            signature: Signature::Bearer(bearer),
            body: Some(b"{}".to_vec()),
            precondition: None,
        };
        let prepared = prepare(call, Some(key()));
        assert_eq!(header(&prepared, "authorization"), Some("Bearer t0k"));
        assert_eq!(header(&prepared, TENANT_HEADER), Some("acme"));
        assert_eq!(header(&prepared, IDEMPOTENCY_KEY_HEADER), Some("k1"));
        assert_eq!(header(&prepared, "content-type"), Some(crate::media::JSON));
        assert_eq!(header(&prepared, IF_MATCH_HEADER), None);
        assert!(is_write(&Method::DELETE) && !is_write(&Method::GET));
    }

    #[test]
    fn an_upload_sends_raw_bytes_and_a_download_asks_for_any_type() {
        let url = "https://erp.example/api/v1/files/5/content".to_owned();
        let signature = Signature::Anonymous;
        let call = Call { method: Method::GET, url, signature, body: None, precondition: None };
        let download = prepare_as(call.clone(), None, Media::FILE_DOWNLOAD);
        assert_eq!(header(&download, "accept"), Some("*/*"));
        assert_eq!(header(&download, "content-type"), None);
        let upload = Call { method: Method::POST, body: Some(b"%PDF".to_vec()), ..call };
        let upload = prepare_as(upload, Some(key()), Media::FILE_UPLOAD);
        assert_eq!(header(&upload, "accept"), Some(crate::media::JSON));
        assert_eq!(header(&upload, "content-type"), Some("application/octet-stream"));
        assert_eq!(header(&upload, IDEMPOTENCY_KEY_HEADER), Some("k1"));
    }

    #[test]
    fn a_tenant_name_beyond_ascii_is_sent_percent_encoded() {
        let tenant = "Société Générale".to_owned();
        let bearer = Bearer { tenant: tenant.clone(), token: "t0k".to_owned() };
        let url = "https://erp.example/api/v1/companies".to_owned();
        let signature = Signature::Bearer(bearer);
        let call = Call { method: Method::GET, url, signature, body: None, precondition: None };
        let expected = Some("Soci%C3%A9t%C3%A9%20G%C3%A9n%C3%A9rale");
        assert_eq!(header(&prepare(call.clone(), None), TENANT_HEADER), expected);
        let refresh = Call { signature: Signature::Tenant(tenant), ..call };
        assert_eq!(header(&prepare(refresh, None), TENANT_HEADER), expected);
    }

    #[test]
    fn a_write_that_expects_a_version_carries_it_as_one_strong_tag() {
        let call = Call {
            method: Method::PATCH,
            url: "https://erp.example/api/v1/companies/Acme".to_owned(),
            signature: Signature::Anonymous,
            body: None,
            precondition: RecordVersion::new("1765612345678901"),
        };
        let prepared = prepare(call, Some(key()));
        assert_eq!(header(&prepared, IF_MATCH_HEADER), Some("\"1765612345678901\""));
    }

    #[test]
    fn sign_in_carries_no_credentials_and_refresh_only_the_tenant() {
        let url = "https://erp.example/api/v1/auth/sign-in".to_owned();
        let signature = Signature::Anonymous;
        let call = Call { method: Method::POST, url, signature, body: None, precondition: None };
        let prepared = prepare(call.clone(), None);
        assert_eq!(header(&prepared, "authorization"), None);
        assert_eq!(header(&prepared, TENANT_HEADER), None);
        assert_eq!(header(&prepared, "content-type"), None);
        let refresh = Call { signature: Signature::Tenant("acme".to_owned()), ..call };
        let prepared = prepare(refresh, None);
        assert_eq!(header(&prepared, TENANT_HEADER), Some("acme"));
        assert_eq!(header(&prepared, "authorization"), None);
    }

    #[test]
    fn a_successful_envelope_gives_its_data() {
        let body = json!({"data": {"name": "Acme"}, "error": null,
            "meta": {"request_id": "r1", "cursor": null, "has_more": null}});
        let reply: Reply<Record> = decode(answer(200, &body)).unwrap();
        assert_eq!(reply.data.get("name"), Some(&json!("Acme")));
        assert_eq!(reply.meta.map(|meta| meta.request_id).as_deref(), Some("r1"));
        assert_eq!(reply.version, None);
        let versioned = Answer { version: RecordVersion::new("v7"), ..answer(200, &body) };
        let reply: Reply<Record> = decode(versioned).unwrap();
        assert_eq!(reply.version, RecordVersion::new("v7"));
    }

    #[test]
    fn a_stale_version_becomes_an_api_error_with_its_code_and_key() {
        let body = json!({"data": null, "meta": {"request_id": "r4", "cursor": null,
            "has_more": null}, "error": {"code": "PRECONDITION_FAILED",
            "message": "Read it again.", "details": []}});
        let refused = decode::<Record>(answer(412, &body));
        let Err(error @ ClientError::Api { status: 412, .. }) = &refused else {
            panic!("{refused:?}");
        };
        assert_eq!(error.code(), Some(ErrorCode::PreconditionFailed));
        assert_eq!(error.idempotency_key(), Some(&key()));
        assert!(!error.outcome_unknown());
    }

    #[test]
    fn a_refusal_before_the_key_lookup_after_an_uncertain_try_stays_unknown() {
        let body = json!({"data": null, "meta": {"request_id": "r6", "cursor": null,
            "has_more": null}, "error": {"code": "RATE_LIMITED", "message": "Slow down.",
            "details": []}});
        let limited = Answer { call_uncertain: true, ..answer(429, &body) };
        let error = decode::<Record>(limited).unwrap_err();
        assert!(matches!(error, ClientError::EarlierTryMayHaveApplied { .. }), "{error:?}");
        assert!(error.outcome_unknown());
        assert_eq!((error.status(), error.code()), (Some(429), Some(ErrorCode::RateLimited)));
        assert_eq!(error.idempotency_key(), Some(&key()));
        // A server error is unknown by itself, and is not wrapped.
        let failed = Answer { call_uncertain: true, ..answer(502, &json!("Bad Gateway")) };
        let error = decode::<Record>(failed).unwrap_err();
        assert!(matches!(error, ClientError::Http { status: 502, .. }), "{error:?}");
    }

    #[test]
    fn an_error_envelope_becomes_an_api_error_with_its_request_id() {
        let body = json!({"data": null, "meta": {"request_id": "r2", "cursor": null,
            "has_more": null}, "error": {"code": "VALIDATION_FAILED", "message": "Check it.",
            "details": [{"field": "abbr", "issue": "is required"}]}});
        let Err(ClientError::Api { status, error, request_id, idempotency_key }) =
            decode::<Record>(answer(422, &body))
        else {
            panic!("expected an API error");
        };
        // A failed write keeps its key, to be sent again.
        assert_eq!(idempotency_key, Some(key()));
        let detail = ErrorDetail { field: "abbr".to_owned(), issue: "is required".to_owned() };
        let expected =
            ApiError::new(ErrorCode::ValidationFailed, "Check it.").with_details(vec![detail]);
        assert_eq!((status, error, request_id.as_deref()), (422, expected, Some("r2")));
    }

    #[test]
    fn a_failure_without_an_envelope_keeps_the_status_and_header_id() {
        let failed = decode::<Record>(answer(502, &json!("Bad Gateway")));
        let Err(ClientError::Http { status, request_id, .. }) = failed else {
            panic!("{failed:?}")
        };
        assert_eq!((status, request_id.as_deref()), (502, Some("header-id")));
    }

    #[test]
    fn a_success_that_is_not_the_envelope_or_lacks_data_is_a_decode_error() {
        let not_envelope = decode::<Record>(answer(200, &json!([1, 2])));
        let Err(error @ ClientError::Decode { status: 200, source: Some(_), .. }) = &not_envelope
        else {
            panic!("{not_envelope:?}");
        };
        // A write's answer that could not be read keeps the write's key.
        assert_eq!(error.idempotency_key(), Some(&key()));
        let body = json!({"data": null, "error": null,
            "meta": {"request_id": "r3", "cursor": null, "has_more": null}});
        let no_data = decode::<Record>(answer(200, &body));
        assert!(matches!(no_data, Err(ClientError::Decode { source: None, .. })));
    }

    #[test]
    fn no_content_is_success_and_a_replay_is_reported() {
        let empty = Answer {
            status: 204,
            request_id: None,
            replayed: true,
            version: None,
            body: Vec::new(),
            file: FileHeaders::default(),
            key: None,
            call_uncertain: false,
        };
        let reply = decode_empty(empty).unwrap();
        assert!(reply.replayed && reply.meta.is_none());
        let refused = decode_empty(answer(404, &json!(null)));
        assert!(matches!(refused, Err(ClientError::Http { status: 404, .. })));
    }
}

#[cfg(test)]
#[path = "refusal_tests.rs"]
mod refusal_tests;
