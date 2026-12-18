// SPDX-License-Identifier: AGPL-3.0-only
//! Sign-in, refresh and sign-out through `fetch`, against the server on another origin: the
//! browser sends `Authorization` and the tenant header only after the server's preflight allowed
//! them, and reads the answers only because the server allowed the page's origin.

use erpcraft_api::{ErrorCode, ListQuery, SignInRequest};
use erpcraft_client::ClientError;
use wasm_bindgen_test::wasm_bindgen_test;

use crate::settings::{server_client, sign_in_request, signed_in, tenant};

#[wasm_bindgen_test]
async fn signing_in_refreshing_and_signing_out_work_through_fetch() {
    let (client, session) = signed_in().await;
    assert!(client.is_signed_in());
    client.list("companies", &ListQuery::default()).await.unwrap();
    let refreshed = client.refresh().await.unwrap();
    assert_ne!(refreshed.refresh_token, session.refresh_token, "a refresh rotates the token");
    client.list("companies", &ListQuery::default()).await.unwrap();
    client.sign_out().await.unwrap();
    assert!(!client.is_signed_in());
    let after = client.list("companies", &ListQuery::default()).await;
    assert!(matches!(after, Err(ClientError::NotSignedIn)), "{after:?}");
    // The session is over on the server too: its last access token, sent by hand, is refused.
    let old = server_client().with_api_key(tenant(), &refreshed.access_token);
    let refused = old.list("companies", &ListQuery::default()).await.unwrap_err();
    assert_eq!(refused.code(), Some(ErrorCode::Unauthenticated), "{refused:?}");
    assert_eq!(refused.status(), Some(401));
}

#[wasm_bindgen_test]
async fn a_wrong_password_is_refused_with_its_code_status_and_request_id() {
    let password = "not the password at all".to_owned();
    let request = SignInRequest { password, ..sign_in_request() };
    let refused = server_client().sign_in(request).await.unwrap_err();
    assert_eq!(refused.code(), Some(ErrorCode::Unauthenticated), "{refused:?}");
    assert_eq!(refused.status(), Some(401));
    assert!(refused.request_id().is_some(), "{refused:?}");
}
