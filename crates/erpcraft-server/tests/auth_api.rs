// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in routes against a real Postgres: sign in, use the access token, refresh, sign
//! out, a tenant named beyond ASCII from sign-in to a bearer request, and the refusals (wrong
//! password, unknown tenant, a spent refresh token, a revoked access token, a missing tenant
//! header or one that does not decode, a refresh token sent as a bearer token). Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use erpcraft_api::encode_tenant_name;
use erpcraft_auth::limits::{ACCOUNT_FAILURE_WINDOW, ACCOUNT_MAX_FAILURES};
use erpcraft_server::{Config, TENANT_HEADER};
use serde_json::{Value, json};

use common::{AheadClock, Fixture, PASSWORD, TENANT, TENANT_NAME, User, request, tenant_header};

const SIGN_IN: &str = "/api/v1/auth/sign-in";
const REFRESH: &str = "/api/v1/auth/refresh";
const SIGN_OUT: &str = "/api/v1/auth/sign-out";
const USD: &str = "/api/v1/currencies/USD";

fn sign_in_body(tenant: &str, email: &str, password: &str) -> Value {
    json!({ "tenant": tenant, "email": email, "password": password })
}

/// `user` speaking with `token` instead of their API key.
fn with_token(user: &User, token: &str) -> User {
    User { api_key: token.to_owned(), ..user.clone() }
}

async fn signed_in(fixture: &Fixture, user: &User) -> Value {
    let body = sign_in_body(TENANT_NAME, &user.email, PASSWORD);
    let reply = fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    reply.body["data"].clone()
}

/// Checks `time` reads like `2026-01-15T09:30:00Z`.
fn assert_iso_8601(time: &Value) {
    let text = time.as_str().unwrap();
    assert_eq!(text.len(), "2026-01-15T09:30:00Z".len(), "{text}");
    assert!(text.ends_with('Z') && text.as_bytes()[10] == b'T', "{text}");
}

#[tokio::test]
async fn signing_in_gives_tokens_that_open_the_api() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let session = signed_in(&fixture, &user).await;
    let access = session["access_token"].as_str().unwrap();
    assert!(access.starts_with("kat_"));
    assert!(session["refresh_token"].as_str().unwrap().starts_with("krt_"));
    assert_iso_8601(&session["access_expires_at"]);
    assert_iso_8601(&session["refresh_expires_at"]);
    let usd = fixture.call(&with_token(&user, access), (Method::GET, USD), None).await;
    assert_eq!(usd.status, StatusCode::OK, "{usd:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_wrong_password_and_an_unknown_tenant_read_the_same() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let mut replies = Vec::new();
    for body in [
        sign_in_body(TENANT_NAME, &user.email, "not the password at all"),
        sign_in_body("No such tenant", &user.email, PASSWORD),
        // The name is not trimmed: a session for a padded name could not be used afterwards.
        sign_in_body(" Test tenant ", &user.email, PASSWORD),
        sign_in_body("Test\0tenant", &user.email, PASSWORD),
        sign_in_body(TENANT_NAME, "nobody@example.com", PASSWORD),
    ] {
        let reply = fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{reply:?}");
        assert_eq!(reply.code(), Some("UNAUTHENTICATED"));
        reply.assert_request_id_matches();
        replies.push(reply.body["error"].clone());
    }
    assert!(replies.windows(2).all(|pair| pair[0] == pair[1]), "{replies:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_locked_account_says_when_to_retry_by_the_sign_in_services_clock() {
    // A clock a day ahead of the system's: a `Retry-After` measured against the system clock
    // would be a day too long.
    let clock = Arc::new(AheadClock(Duration::from_hours(24)));
    let fixture = Fixture::with_clock(Config::default(), clock).await;
    let user = fixture.user("ana@example.com", &[]).await;
    let wrong = sign_in_body(TENANT_NAME, &user.email, "not the password at all");
    let mut locked = None;
    for _ in 0..=ACCOUNT_MAX_FAILURES {
        let attempt = request(None, (Method::POST, SIGN_IN), (Some(&wrong), None));
        let reply = fixture.send(attempt).await;
        if reply.status == StatusCode::TOO_MANY_REQUESTS {
            locked = Some(reply);
            break;
        }
    }
    let locked = locked.expect("the account locks after its failures");
    assert_eq!(locked.code(), Some("RATE_LIMITED"));
    let retry_after: u64 = locked.header("retry-after").expect("a lock says when").parse().unwrap();
    let lockout = ACCOUNT_FAILURE_WINDOW.as_secs();
    assert!((1..=lockout).contains(&retry_after), "Retry-After {retry_after} s");
    fixture.finish().await;
}

#[tokio::test]
async fn a_sign_in_body_that_is_not_the_right_json_is_a_bad_request() {
    let fixture = Fixture::new().await;
    let request = Request::builder()
        .method(Method::POST)
        .uri(SIGN_IN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{\"tenant\": "))
        .unwrap();
    let reply = fixture.send(request).await;
    assert_eq!((reply.status, reply.code()), (StatusCode::BAD_REQUEST, Some("BAD_REQUEST")));
    fixture.finish().await;
}

fn refresh_request(refresh_token: &str) -> Request<Body> {
    let body = json!({ "refresh_token": refresh_token });
    Request::builder()
        .method(Method::POST)
        .uri(REFRESH)
        .header(TENANT_HEADER, tenant_header())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

#[tokio::test]
async fn refreshing_gives_a_new_pair_and_spends_the_old_refresh_token() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let session = signed_in(&fixture, &user).await;
    let old = session["refresh_token"].as_str().unwrap();
    let fresh = fixture.send(refresh_request(old)).await;
    assert_eq!(fresh.status, StatusCode::OK, "{fresh:?}");
    let new_access = fresh.body["data"]["access_token"].as_str().unwrap();
    assert_ne!(new_access, session["access_token"].as_str().unwrap());
    let spent = fixture.send(refresh_request(old)).await;
    let refused = (StatusCode::UNAUTHORIZED, Some("UNAUTHENTICATED"));
    assert_eq!((spent.status, spent.code()), refused);
    fixture.finish().await;
}

#[tokio::test]
async fn signing_out_revokes_the_session_and_its_token_is_refused() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let session = signed_in(&fixture, &user).await;
    let speaker = with_token(&user, session["access_token"].as_str().unwrap());
    let out = fixture.send(request(Some(&speaker), (Method::POST, SIGN_OUT), (None, None))).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT, "{out:?}");
    assert_eq!(out.body, Value::Null);
    let after = fixture.call(&speaker, (Method::GET, USD), None).await;
    let refused = (StatusCode::UNAUTHORIZED, Some("UNAUTHENTICATED"));
    assert_eq!((after.status, after.code()), refused);
    after.assert_request_id_matches();
    fixture.finish().await;
}

#[tokio::test]
async fn a_request_without_its_tenant_or_with_a_refresh_token_is_refused() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let no_tenant = Request::builder()
        .uri(USD)
        .header(header::AUTHORIZATION, format!("Bearer {}", user.api_key))
        .body(Body::empty())
        .unwrap();
    let reply = fixture.send(no_tenant).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{reply:?}");
    let session = signed_in(&fixture, &user).await;
    let refresh_as_bearer = with_token(&user, session["refresh_token"].as_str().unwrap());
    let reply = fixture.call(&refresh_as_bearer, (Method::GET, USD), None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{reply:?}");
    let nothing = fixture.send(request(None, (Method::GET, USD), (None, None))).await;
    let refused = (StatusCode::UNAUTHORIZED, Some("UNAUTHENTICATED"));
    assert_eq!((nothing.status, nothing.code()), refused);
    fixture.finish().await;
}

/// A tenant's name with letters beyond ASCII and a space.
const NON_ASCII_TENANT: &str = "Société Générale";

/// Renames the seeded tenant to `name`, as the database's administrator (the application role
/// only reads tenants).
async fn rename_tenant(fixture: &Fixture, name: &str) {
    sqlx::query("UPDATE tenants SET name = $1 WHERE id = $2")
        .bind(name)
        .bind(TENANT)
        .execute(&fixture.db.pool)
        .await
        .unwrap();
}

/// A read of USD with bearer `token` and `tenant` as the tenant header's value, sent as given.
fn read_usd(token: &str, tenant: &str) -> Request<Body> {
    Request::builder()
        .uri(USD)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(TENANT_HEADER, tenant)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn a_tenant_named_beyond_ascii_signs_in_and_names_itself_percent_encoded() {
    let fixture = Fixture::new().await;
    rename_tenant(&fixture, NON_ASCII_TENANT).await;
    let user = fixture.user("ana@example.com", &[]).await;
    let body = sign_in_body(NON_ASCII_TENANT, &user.email, PASSWORD);
    let reply = fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    let access = reply.body["data"]["access_token"].as_str().unwrap();
    let encoded = encode_tenant_name(NON_ASCII_TENANT);
    assert_eq!(encoded, "Soci%C3%A9t%C3%A9%20G%C3%A9n%C3%A9rale");
    let usd = fixture.send(read_usd(access, &encoded)).await;
    assert_eq!(usd.status, StatusCode::OK, "{usd:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_tenant_header_that_does_not_decode_reads_as_an_unknown_tenant() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let unknown = encode_tenant_name("No such tenant");
    // The raw name is no longer read: its space should have been sent as `%20`.
    let mut errors = Vec::new();
    for tenant in [unknown.as_str(), "Test%2", "Test%zztenant", "%FF", TENANT_NAME] {
        let reply = fixture.send(read_usd(&user.api_key, tenant)).await;
        let refused = (StatusCode::UNAUTHORIZED, Some("UNAUTHENTICATED"));
        assert_eq!((reply.status, reply.code()), refused, "{tenant}: {reply:?}");
        errors.push(reply.body["error"].clone());
    }
    // Values that decode, to a name no tenant can have: white space at either end of the real
    // name, and a NUL, which Postgres would refuse as a parameter.
    for tenant in ["%20Test%20tenant", "Test%20tenant%20", "Test%00tenant"] {
        let reply = fixture.send(read_usd(&user.api_key, tenant)).await;
        let refused = (StatusCode::UNAUTHORIZED, Some("UNAUTHENTICATED"));
        assert_eq!((reply.status, reply.code()), refused, "{tenant}: {reply:?}");
        errors.push(reply.body["error"].clone());
    }
    assert!(errors.windows(2).all(|pair| pair[0] == pair[1]), "{errors:?}");
    let known = fixture.send(read_usd(&user.api_key, &tenant_header())).await;
    assert_eq!(known.status, StatusCode::OK, "{known:?}");
    fixture.finish().await;
}
