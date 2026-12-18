// SPDX-License-Identifier: AGPL-3.0-only
//! Redirects in a browser: `fetch` follows them itself (reqwest has no redirect policy there),
//! so the client cannot refuse one as it does natively. These tests show what the browser does
//! with the bearer token on a `307` from the fixture to another origin (the fixture's second
//! port, and the server): it takes `Authorization` off the request, as the Fetch standard says
//! for a redirect to another origin, and keeps the other headers. Sent onwards from a redirect
//! between two origins that are not the page's, the request's origin is `null`, which the
//! server never lists, so the server's preflight refuses it and the call fails as a network
//! error before anything is read.

use erpcraft_api::ErrorCode;
use erpcraft_client::{ClientError, RecordRef, RetryPolicy};
use serde_json::Value;
use wasm_bindgen_test::wasm_bindgen_test;

use crate::settings::{fixture_client, signed_in, tenant};

#[wasm_bindgen_test]
async fn authorization_is_dropped_on_a_redirect_to_another_origin() {
    let client = fixture_client().with_retry_policy(RetryPolicy::NONE);
    // The fixture redirects to its echo on its other port, which says what arrived.
    let seen = client.read("redirect-to-echo", RecordRef::Name("headers")).await.unwrap();
    assert_eq!(seen["authorization"], Value::Bool(false), "{seen:?}");
    assert_eq!(seen["tenant"], Value::Bool(true), "{seen:?}");
}

#[wasm_bindgen_test]
async fn a_redirect_to_the_server_on_another_origin_never_signs_the_request() {
    let (_server, session) = signed_in().await;
    // A real access token: had the browser kept it, the server would answer the redirected read.
    let client = fixture_client()
        .with_api_key(tenant(), &session.access_token)
        .with_retry_policy(RetryPolicy::NONE);
    let result = client.read("redirect-to-server", RecordRef::Name("company")).await;
    let unsigned = match &result {
        // The server refused the preflight of a request from origin `null`.
        Err(ClientError::Transport { .. }) => true,
        // A browser that sent the page's origin onwards: the request came without the token.
        Err(error) => error.code() == Some(ErrorCode::Unauthenticated),
        Ok(_) => false,
    };
    assert!(unsigned, "{result:?}");
}
