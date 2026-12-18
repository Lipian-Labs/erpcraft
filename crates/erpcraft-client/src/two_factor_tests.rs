// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor calls' tests, against a server on this machine: each signs with the session's
//! access token and sends no idempotency key; without a session (or with an API key) nothing is
//! sent; a change is never sent a second time once it may have reached the server; a wrong code
//! (`SECOND_FACTOR_INVALID`, a `401`) reaches the caller with its code and leaves the session as
//! it was, while `UNAUTHENTICATED` is the caller's cue to refresh; and confirming keeps this
//! session.

use std::time::Duration;

use erpcraft_api::{ErrorCode, SETUP_ID_FIELD, TwoFactorSetupProof};
use serde_json::{Value, json};

use super::*;
use crate::credentials::tests::session;
use crate::credentials::{Credentials, Stamp};
use crate::loopback::{Canned, closed_base, envelope, listener_and_client, serve};
use crate::retry::RetryPolicy;

/// A code as typed, looked for in every error's text.
const CODE: &str = "246810";

/// The one recovery code the canned answers give.
const RECOVERY_CODE: &str = "AAAA-BBBB-CCCC-DDDD";

/// The secret the canned set-up gives.
const SECRET: &str = "JBSWY3DPEHPK3PXP";

/// The set-up's id the canned set-up gives.
const SETUP_ID: &str = "5f0c8a2e-3b1d-4c6e-9a7f-2d4b6c8e0a1f";

/// A two-factor route, to run the same check on each.
#[derive(Debug, Clone, Copy)]
enum Route {
    SetUp,
    Confirm,
    RecoveryCodes,
    Disable,
}

/// The routes that take a code.
const CODE_ROUTES: [Route; 3] = [Route::Confirm, Route::RecoveryCodes, Route::Disable];

/// Every route that changes something.
const CHANGES: [Route; 4] = [Route::SetUp, Route::Confirm, Route::RecoveryCodes, Route::Disable];

fn code() -> TwoFactorCodeRequest {
    TwoFactorCodeRequest { code: CODE.to_owned() }
}

/// The confirm's body with [`CODE`], naming `setup_id`.
fn confirm(setup_id: Option<&str>) -> TwoFactorConfirmRequest {
    TwoFactorConfirmRequest { code: CODE.to_owned(), setup_id: setup_id.map(str::to_owned) }
}

fn setup_request() -> TwoFactorSetupRequest {
    TwoFactorSetupRequest { user_name: None, current_password: Some("Correct horse 1".to_owned()) }
}

/// Sends `route`'s request, dropping what a success gives.
async fn send(client: &Client, route: Route) -> Result<(), ClientError> {
    match route {
        Route::SetUp => client.set_up_two_factor(setup_request()).await.map(|_| ()),
        Route::Confirm => client.confirm_two_factor(confirm(None)).await.map(|_| ()),
        Route::RecoveryCodes => client.replace_recovery_codes(code()).await.map(|_| ()),
        Route::Disable => client.disable_two_factor(code()).await,
    }
}

fn sign_in(client: &Client, suffix: &str) {
    let credentials = Credentials::Session { tenant: "acme".to_owned(), session: session(suffix) };
    client.session_state().with(|store| store.set(credentials));
}

fn stamp(client: &Client) -> Stamp {
    client.session_state().with(|store| store.stamp())
}

fn status_body() -> Value {
    json!({"is_on": true, "recovery_codes_left": 10, "is_available": true})
}

fn codes_body() -> Value {
    json!({"recovery_codes": [RECOVERY_CODE]})
}

fn no_content() -> Canned {
    Canned::Answer { status: "204 No Content", headers: String::new(), body: String::new() }
}

/// An error envelope with `code`, answered with `status` and the extra `headers`.
fn refusal_with(status: &'static str, code: &str, headers: &str) -> Canned {
    let meta = json!({"request_id": "r9", "cursor": null, "has_more": null});
    let error = json!({"code": code, "message": "Refused.", "details": []});
    let body = json!({"data": null, "error": error, "meta": meta}).to_string();
    Canned::Answer { status, headers: headers.to_owned(), body }
}

fn refusal(status: &'static str, code: &str) -> Canned {
    refusal_with(status, code, "")
}

fn unavailable() -> Canned {
    refusal("503 Service Unavailable", "UNAVAILABLE")
}

/// A `429` asking for no wait at all, which a read would be sent again after at once.
fn rate_limited() -> Canned {
    refusal_with("429 Too Many Requests", "RATE_LIMITED", "retry-after: 0\r\n")
}

fn lost() -> Canned {
    Canned::Lost
}

/// The default policy with waits of a millisecond, so a retry, if one were sent, costs no time.
fn quick() -> RetryPolicy {
    let wait = Duration::from_millis(1);
    RetryPolicy { base_delay: wait, max_delay: wait, ..RetryPolicy::default() }
}

#[tokio::test(flavor = "current_thread")]
async fn the_status_is_read_with_the_access_token_and_no_key() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let server = serve(listener, vec![Canned::ok("", envelope(&status_body()))]);
    let status = client.two_factor_status().await.unwrap();
    let expected = TwoFactorStatus {
        is_on: true,
        recovery_codes_left: 10,
        is_available: true,
        is_required: false,
        setup_proof: None,
    };
    assert_eq!(status, expected);
    let sent = server.join().unwrap();
    let head = &sent[0].head;
    assert!(head.starts_with("get /api/v1/two-factor "), "{head}");
    assert!(head.contains("authorization: bearer secret-access-1\r\n"), "{head}");
    assert!(head.contains("x-tenant: acme\r\n"), "{head}");
    assert!(!head.contains("idempotency-key"), "{head}");
}

#[tokio::test(flavor = "current_thread")]
async fn each_change_posts_its_body_signed_and_with_no_key() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let uri = format!("otpauth://totp/ERPCraft:ana?secret={SECRET}");
    let setup = json!({"secret": SECRET, "otpauth_uri": uri, "setup_id": SETUP_ID});
    let answers = vec![
        Canned::ok("", envelope(&setup)),
        Canned::ok("", envelope(&codes_body())),
        Canned::ok("", envelope(&codes_body())),
        no_content(),
    ];
    let server = serve(listener, answers);
    let begun = client.set_up_two_factor(setup_request()).await.unwrap();
    assert_eq!((begun.secret.as_str(), begun.otpauth_uri.as_str()), (SECRET, uri.as_str()));
    assert_eq!(begun.setup_id.as_deref(), Some(SETUP_ID));
    let confirmed = client.confirm_two_factor(confirm(begun.setup_id.as_deref())).await.unwrap();
    assert_eq!(confirmed.recovery_codes, [RECOVERY_CODE]);
    let replaced = client.replace_recovery_codes(code()).await.unwrap();
    assert_eq!(replaced.recovery_codes, [RECOVERY_CODE]);
    client.disable_two_factor(code()).await.unwrap();
    let shown = format!("{begun:?} {confirmed:?} {replaced:?}");
    assert!(!shown.contains(SECRET) && !shown.contains(RECOVERY_CODE), "{shown}");
    let sent = server.join().unwrap();
    let expected = [
        ("post /api/v1/two-factor/setup ", json!({"current_password": "Correct horse 1"})),
        ("post /api/v1/two-factor/confirm ", json!({"code": CODE, "setup_id": SETUP_ID})),
        ("post /api/v1/two-factor/recovery-codes ", json!({"code": CODE})),
        ("post /api/v1/two-factor/disable ", json!({"code": CODE})),
    ];
    assert_eq!(sent.len(), expected.len());
    for (request, (line, body)) in sent.iter().zip(expected) {
        let head = &request.head;
        assert!(head.starts_with(line), "{head}");
        assert!(head.contains("authorization: bearer secret-access-1\r\n"), "{head}");
        assert!(!head.contains("idempotency-key"), "{head}");
        assert_eq!(serde_json::from_str::<Value>(&request.body).unwrap(), body, "{line}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn without_a_session_nothing_is_sent() {
    // Nothing listens on that port: a call that sent anything would fail as a transport error.
    let anonymous = Client::new(&closed_base()).unwrap();
    let keyed = Client::new(&closed_base()).unwrap().with_api_key("acme", "key-1");
    for client in [anonymous, keyed] {
        let status = client.two_factor_status().await;
        assert!(matches!(status, Err(ClientError::NotSignedIn)), "{status:?}");
        for route in CHANGES {
            let sent = send(&client, route).await;
            assert!(matches!(sent, Err(ClientError::NotSignedIn)), "{route:?}: {sent:?}");
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_bound_client_whose_session_was_replaced_sends_nothing() {
    let client = Client::new(&closed_base()).unwrap();
    sign_in(&client, "1");
    let bound = client.bound().unwrap();
    sign_in(&client, "successor");
    let status = bound.two_factor_status().await;
    assert!(matches!(status, Err(ClientError::SessionChanged)), "{status:?}");
    let confirmed = bound.confirm_two_factor(confirm(None)).await;
    assert!(matches!(confirmed, Err(ClientError::SessionChanged)), "{confirmed:?}");
    let off = bound.disable_two_factor(code()).await;
    assert!(matches!(off, Err(ClientError::SessionChanged)), "{off:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn the_status_says_when_the_organisation_requires_the_factor() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let body = json!({"is_on": false, "recovery_codes_left": 0, "is_available": true,
                      "is_required": true});
    let server = serve(listener, vec![Canned::ok("", envelope(&body))]);
    let status = client.two_factor_status().await.unwrap();
    assert!(status.is_required);
    assert!(!status.is_on);
    server.join().unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn the_status_names_the_proof_and_an_older_servers_answers_read_without_it() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let named = json!({"is_on": false, "recovery_codes_left": 0, "is_available": true,
                       "is_required": false, "setup_proof": "none"});
    let older = json!({"secret": SECRET, "otpauth_uri": "otpauth://totp/x"});
    let answers = vec![
        Canned::ok("", envelope(&named)),
        Canned::ok("", envelope(&status_body())),
        Canned::ok("", envelope(&older)),
        Canned::ok("", envelope(&codes_body())),
    ];
    let server = serve(listener, answers);
    let status = client.two_factor_status().await.unwrap();
    assert_eq!(status.setup_proof, Some(TwoFactorSetupProof::Nothing));
    let status = client.two_factor_status().await.unwrap();
    assert_eq!(status.setup_proof, None);
    let begun = client.set_up_two_factor(setup_request()).await.unwrap();
    assert_eq!(begun.setup_id, None);
    // With no id to send, the confirm is the code alone, as an older client's.
    client.confirm_two_factor(confirm(begun.setup_id.as_deref())).await.unwrap();
    let sent = server.join().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&sent[3].body).unwrap(), json!({"code": CODE}));
}

#[tokio::test(flavor = "current_thread")]
async fn a_replaced_set_up_reaches_the_caller_as_a_conflict_naming_the_set_up() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let meta = json!({"request_id": "r9", "cursor": null, "has_more": null});
    let detail = json!({"field": SETUP_ID_FIELD, "issue": "is not the set-up waiting"});
    let error = json!({"code": "CONFLICT", "message": "Replaced.", "details": [detail]});
    let body = json!({"data": null, "error": error, "meta": meta}).to_string();
    let answer = Canned::Answer { status: "409 Conflict", headers: String::new(), body };
    let server = serve(listener, vec![answer]);
    let error = client.confirm_two_factor(confirm(Some(SETUP_ID))).await.unwrap_err();
    assert_eq!(error.code(), Some(ErrorCode::Conflict));
    assert!(!error.outcome_unknown());
    let ClientError::Api { error: api, .. } = &error else { panic!("{error:?}") };
    assert_eq!(api.details[0].field, SETUP_ID_FIELD);
    assert!(client.is_signed_in());
    assert_eq!(server.join().unwrap().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_wrong_code_reaches_the_caller_and_leaves_the_session_as_it_was() {
    for route in CODE_ROUTES {
        let (listener, client) = listener_and_client();
        sign_in(&client, "1");
        let before = stamp(&client);
        let answers = vec![
            refusal("401 Unauthorized", "SECOND_FACTOR_INVALID"),
            Canned::ok("", envelope(&status_body())),
        ];
        let server = serve(listener, answers);
        let error = send(&client, route).await.unwrap_err();
        assert!(matches!(error, ClientError::Api { status: 401, .. }), "{route:?}: {error:?}");
        assert_eq!(error.code(), Some(ErrorCode::SecondFactorInvalid), "{route:?}");
        assert!(!format!("{error} {error:?}").contains(CODE), "{route:?}");
        // Not signed out, not refreshed: the next call signs with the same access token.
        assert!(client.is_signed_in(), "{route:?}");
        assert_eq!(stamp(&client), before, "{route:?}");
        client.two_factor_status().await.unwrap();
        let sent = server.join().unwrap();
        let head = &sent[1].head;
        assert!(head.starts_with("get /api/v1/two-factor "), "{route:?}: {head}");
        assert!(head.contains("authorization: bearer secret-access-1\r\n"), "{route:?}: {head}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn an_expired_access_token_is_unauthenticated_and_a_refresh_lets_the_code_through() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let answers = vec![
        refusal("401 Unauthorized", "UNAUTHENTICATED"),
        Canned::ok("", envelope(&json!(session("2")))),
        Canned::ok("", envelope(&codes_body())),
    ];
    let server = serve(listener, answers);
    let error = client.confirm_two_factor(confirm(None)).await.unwrap_err();
    assert_eq!(error.code(), Some(ErrorCode::Unauthenticated));
    // The client neither signs out nor refreshes by itself: the caller refreshes on the code.
    assert!(client.is_signed_in());
    client.refresh().await.unwrap();
    let confirmed = client.confirm_two_factor(confirm(None)).await.unwrap();
    assert_eq!(confirmed.recovery_codes, [RECOVERY_CODE]);
    let sent = server.join().unwrap();
    let (refresh, again) = (&sent[1], &sent[2]);
    assert!(refresh.head.starts_with("post /api/v1/auth/refresh "), "{}", refresh.head);
    assert!(refresh.body.contains("secret-refresh-1"), "{}", refresh.body);
    assert!(again.head.contains("authorization: bearer secret-access-2\r\n"), "{}", again.head);
    assert_eq!(again.body, sent[0].body);
}

#[tokio::test(flavor = "current_thread")]
async fn confirming_keeps_this_session_and_its_binding() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let bound = client.bound().unwrap();
    let before = stamp(&client);
    let answers =
        vec![Canned::ok("", envelope(&codes_body())), Canned::ok("", envelope(&status_body()))];
    let server = serve(listener, answers);
    bound.confirm_two_factor(confirm(None)).await.unwrap();
    assert!(bound.is_current());
    assert_eq!(stamp(&client), before);
    bound.two_factor_status().await.unwrap();
    let sent = server.join().unwrap();
    assert!(sent[1].head.contains("authorization: bearer secret-access-1\r\n"), "{sent:?}");
}

/// An answer the server gives once, the error code the caller then sees, and whether the
/// change's outcome is then not known.
type LostCase = (fn() -> Canned, Option<ErrorCode>, bool);

#[tokio::test(flavor = "current_thread")]
async fn a_change_is_never_sent_again_once_it_may_have_reached_the_server() {
    // The server's port closes once its one answer is taken: a retry would find no server and
    // end as a transport error that sent nothing, so the error below proves none was sent.
    let cases: [LostCase; 3] = [
        (unavailable, Some(ErrorCode::Unavailable), true),
        (rate_limited, Some(ErrorCode::RateLimited), false),
        (lost, None, true),
    ];
    for route in CHANGES {
        for (answer, expected_code, unknown) in cases {
            let (listener, client) = listener_and_client();
            let client = client.with_retry_policy(quick());
            sign_in(&client, "1");
            let server = serve(listener, vec![answer()]);
            let error = send(&client, route).await.unwrap_err();
            let seen = (error.code(), error.outcome_unknown());
            assert_eq!(seen, (expected_code, unknown), "{route:?}: {error:?}");
            assert_eq!(server.join().unwrap().len(), 1, "{route:?}");
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_success_whose_body_is_not_the_answer_was_applied_and_is_not_sent_again() {
    // The change is made and its one-time result is gone: the error says so by its status, not
    // by `outcome_unknown`, and nothing is sent a second time.
    for route in [Route::Confirm, Route::RecoveryCodes] {
        let (listener, client) = listener_and_client();
        let client = client.with_retry_policy(quick());
        sign_in(&client, "1");
        let server = serve(listener, vec![Canned::ok("", "not the envelope".to_owned())]);
        let error = send(&client, route).await.unwrap_err();
        assert!(matches!(error, ClientError::Decode { status: 200, .. }), "{route:?}: {error:?}");
        assert!(!error.outcome_unknown(), "{route:?}");
        assert_eq!(server.join().unwrap().len(), 1, "{route:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_status_is_read_again_after_a_503_as_any_read() {
    let (listener, client) = listener_and_client();
    let client = client.with_retry_policy(quick());
    sign_in(&client, "1");
    let answers = vec![unavailable(), Canned::ok("", envelope(&status_body()))];
    let server = serve(listener, answers);
    let status = client.two_factor_status().await.unwrap();
    assert!(status.is_on);
    assert_eq!(server.join().unwrap().len(), 2);
}
