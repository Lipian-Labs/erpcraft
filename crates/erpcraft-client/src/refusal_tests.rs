// SPDX-License-Identifier: AGPL-3.0-only
//! How a failed answer's error envelope is read (`failure`, `read_refusal`): an error code this
//! build does not know (a newer server's) keeps its message, status and request id as
//! [`ClientError::UnknownCode`], never reads as a code (`UNAUTHENTICATED` least of all) nor as a
//! success, and is classified by its status; a known code beside fields that do not read keeps
//! its code.

use erpcraft_api::Record;
use serde_json::json;

use super::tests::{answer, key};
use super::*;

fn newer_refusal(code: &str) -> serde_json::Value {
    json!({"data": null, "meta": {"request_id": "r5", "cursor": null, "has_more": null},
        "error": {"code": code, "message": "Ask again later.", "details": []}})
}

#[test]
fn an_error_code_this_client_does_not_know_keeps_the_message_status_and_request_id() {
    let refused = decode::<Record>(answer(409, &newer_refusal("SOMETHING_NEWER")));
    let Err(error @ ClientError::UnknownCode { code, message, .. }) = &refused else {
        panic!("{refused:?}");
    };
    assert_eq!((code.as_str(), message.as_str()), ("SOMETHING_NEWER", "Ask again later."));
    assert_eq!((error.status(), error.request_id()), (Some(409), Some("r5")));
    assert_eq!(error.idempotency_key(), Some(&key()));
    assert_eq!(error.code(), None);
    assert!(!error.outcome_unknown() && !error.server_refused());
    assert!(error.to_string().contains("Ask again later."), "{error}");
    // Without a request id in the envelope, the header's.
    let body = json!({"error": {"code": "SOMETHING_NEWER", "message": "New."}});
    let refused = decode_empty(answer(400, &body)).unwrap_err();
    assert_eq!(refused.request_id(), Some("header-id"));
}

#[test]
fn an_unknown_code_on_a_401_never_reads_as_unauthenticated_nor_as_success() {
    for status in [401, 403] {
        let refused = decode::<Record>(answer(status, &newer_refusal("SESSION_NEWER")));
        let Err(error) = refused else { panic!("a refusal read as a success") };
        assert!(matches!(error, ClientError::UnknownCode { .. }), "{error:?}");
        assert_eq!((error.code(), error.status()), (None, Some(status)));
    }
    let empty = decode_empty(answer(401, &newer_refusal("SESSION_NEWER")));
    assert!(matches!(empty, Err(ClientError::UnknownCode { status: 401, .. })), "{empty:?}");
}

#[test]
fn an_unknown_code_is_unknown_after_a_server_error_or_an_uncertain_try() {
    let failed = decode::<Record>(answer(503, &newer_refusal("SOMETHING_NEWER"))).unwrap_err();
    assert!(matches!(failed, ClientError::UnknownCode { .. }) && failed.outcome_unknown());
    let after = Answer { call_uncertain: true, ..answer(409, &newer_refusal("NEWER")) };
    let error = decode::<Record>(after).unwrap_err();
    assert!(matches!(error, ClientError::EarlierTryMayHaveApplied { .. }), "{error:?}");
    assert_eq!((error.status(), error.request_id()), (Some(409), Some("r5")));
}

#[test]
fn a_known_code_beside_details_that_do_not_read_keeps_its_code() {
    let body = json!({"meta": {"request_id": "r7"}, "error": {"code": "UNAUTHENTICATED",
        "message": "Sign in again.", "details": "not a list"}});
    let error = decode::<Record>(answer(401, &body)).unwrap_err();
    assert!(matches!(error, ClientError::Api { .. }), "{error:?}");
    assert_eq!(error.code(), Some(ErrorCode::Unauthenticated));
    assert_eq!(error.request_id(), Some("r7"));
    // An error that names no code or no message is no envelope.
    let body = json!({"error": {"message": "No code."}});
    let error = decode::<Record>(answer(409, &body)).unwrap_err();
    assert!(matches!(error, ClientError::Http { status: 409, .. }), "{error:?}");
}
