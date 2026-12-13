// SPDX-License-Identifier: AGPL-3.0-only
//! [`ClientError::outcome_unknown`] on literal errors: true exactly when nothing tells whether
//! the request took effect, and then a record write's error carries its key.

use std::sync::Arc;

use erpcraft_api::{ApiError, ErrorCode};

use super::*;

fn key() -> IdempotencyKey {
    IdempotencyKey::parse("k-9").unwrap()
}

fn api(status: u16, code: ErrorCode) -> ClientError {
    let error = ApiError::new(code, "Refused.");
    ClientError::Api { status, error, request_id: None, idempotency_key: Some(key()) }
}

fn http(status: u16) -> ClientError {
    ClientError::Http { status, request_id: None, idempotency_key: Some(key()) }
}

fn too_large(status: u16) -> ClientError {
    ClientError::BodyTooLarge { status, limit: 1, idempotency_key: Some(key()) }
}

fn unread(status: u16) -> ClientError {
    let source = UnreadCause::TimedOut(Duration::from_secs(1));
    ClientError::BodyUnread { status, request_id: None, source, idempotency_key: Some(key()) }
}

/// A transport failure before anything was sent: the request could not be built.
fn unsent() -> ClientError {
    let source = reqwest::Client::new().get("not a url").build().unwrap_err();
    ClientError::Transport { source, idempotency_key: Some(key()) }
}

#[test]
fn a_server_error_status_leaves_the_outcome_unknown_and_keeps_the_key() {
    let unknown = [
        api(500, ErrorCode::Internal),
        api(503, ErrorCode::Unavailable),
        http(502),
        http(504),
        too_large(500),
        unread(503),
    ];
    for error in unknown {
        assert!(error.outcome_unknown(), "{error:?}");
        assert_eq!(error.idempotency_key(), Some(&key()), "{error:?}");
    }
}

#[test]
fn a_refusal_or_a_success_tells_the_outcome() {
    let known = [
        api(412, ErrorCode::PreconditionFailed),
        api(409, ErrorCode::Conflict),
        api(422, ErrorCode::ValidationFailed),
        api(429, ErrorCode::RateLimited),
        http(404),
        unread(429),
        too_large(200),
        too_large(413),
        ClientError::Decode { status: 201, source: None, idempotency_key: Some(key()) },
    ];
    for error in known {
        assert!(!error.outcome_unknown(), "{error:?}");
    }
    let source = <serde_json::Error as serde::de::Error>::custom("not a company");
    let applied = ClientError::Convert { source, idempotency_key: Some(key()) };
    assert!(!applied.outcome_unknown());
}

#[test]
fn nothing_sent_means_nothing_done() {
    assert!(!unsent().outcome_unknown());
    let unsent_errors = [
        ClientError::NotSignedIn,
        ClientError::SessionChanged,
        ClientError::RefreshSpent,
        ClientError::CredentialsChanged,
        ClientError::InvalidPath("..".to_owned()),
        ClientError::InvalidIdempotencyKey,
        ClientError::FeedEnded,
    ];
    for error in unsent_errors {
        assert!(!error.outcome_unknown(), "{error:?}");
    }
    let closed = ClientError::FeedClosed { source: Arc::new(http(502)) };
    assert!(!closed.outcome_unknown());
}

#[test]
fn an_incomplete_sign_out_is_unknown_only_when_its_cause_is() {
    let revocation = crate::session::tests::revocation();
    let lost = ClientError::SignOutIncomplete {
        revocation: revocation.clone(),
        source: Box::new(http(502)),
    };
    assert!(lost.outcome_unknown());
    let never_sent = ClientError::SignOutIncomplete { revocation, source: Box::new(unsent()) };
    assert!(!never_sent.outcome_unknown());
}

#[test]
fn an_earlier_try_that_may_have_applied_leaves_the_outcome_unknown() {
    // The last try sent nothing, or was refused before the key lookup: alone, not applied.
    for last in [unsent(), api(429, ErrorCode::RateLimited), api(401, ErrorCode::Unauthenticated)] {
        assert!(!last.outcome_unknown(), "{last:?}");
        let status = last.status();
        let error = last.after_uncertain_try(true);
        assert!(error.outcome_unknown(), "{error:?}");
        assert_eq!(error.idempotency_key(), Some(&key()));
        assert_eq!(error.status(), status);
        assert!(!error.server_refused());
    }
    // Not wrapped without an uncertain try, nor when the last try is unknown by itself.
    let alone = unsent().after_uncertain_try(false);
    assert!(matches!(alone, ClientError::Transport { .. }), "{alone:?}");
    let failed = http(502).after_uncertain_try(true);
    assert!(matches!(failed, ClientError::Http { status: 502, .. }), "{failed:?}");
}
