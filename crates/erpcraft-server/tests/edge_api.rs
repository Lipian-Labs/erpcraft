// SPDX-License-Identifier: AGPL-3.0-only
//! What every response shares, against a real Postgres: the envelope and the request id on
//! success and on each error class (unknown route, wrong method, unreadable or oversized body,
//! refused credentials), the security headers, the rate limits reached with small configured
//! limits, and health and readiness. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use erpcraft_api::REQUEST_ID_HEADER;
use erpcraft_auth::AuthService;
use erpcraft_auth::clock::SystemClock;
use erpcraft_server::{AppState, Config, PoolSettings, RateLimits, app, connect_lazy};
use serde_json::{Value, json};
use tower::ServiceExt;

use common::{CLIENT, Fixture, PASSWORD, TENANT_NAME, US, request};

const COMPANIES: &str = "/api/v1/companies";

fn get(uri: &str) -> Request<Body> {
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

fn assert_envelope_error(reply: &common::Reply, status: StatusCode, code: &str) {
    assert_eq!((reply.status, reply.code()), (status, Some(code)), "{reply:?}");
    assert_eq!(reply.body["data"], Value::Null);
    assert_eq!(reply.header(header::CONTENT_TYPE.as_str()), Some("application/json"));
    reply.assert_request_id_matches();
}

#[tokio::test]
async fn health_answers_without_the_database_or_credentials() {
    let fixture = Fixture::new().await;
    let reply = fixture.send(get("/healthz")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["data"], json!({ "status": "ok" }));
    reply.assert_request_id_matches();
    assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    assert_eq!(reply.header("x-ratelimit-limit"), None);
    let ready = fixture.send(get("/readyz")).await;
    assert_eq!(ready.status, StatusCode::OK, "{ready:?}");
    assert_eq!(ready.body["data"], json!({ "status": "ready" }));
    fixture.finish().await;
}

#[tokio::test]
async fn readiness_is_503_while_the_database_is_out_of_reach() {
    let fixture = Fixture::new().await;
    let settings =
        PoolSettings { acquire_timeout: Duration::from_millis(500), ..PoolSettings::default() };
    let missing = fixture.db.admin.clone().database("erpcraft_no_such_database");
    let pool = connect_lazy(missing, &settings);
    let auth = AuthService::new(pool.clone(), Arc::new(SystemClock)).unwrap();
    let state = AppState::with_auth(pool, auth, Config::default()).unwrap();
    let router = app(state).layer(MockConnectInfo(CLIENT));
    let ready = router.clone().oneshot(get("/readyz")).await.unwrap();
    assert_eq!(ready.status(), StatusCode::SERVICE_UNAVAILABLE);
    // Liveness never asks the database, so a failover does not get the server restarted.
    let health = router.oneshot(get("/healthz")).await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    fixture.finish().await;
}

#[tokio::test]
async fn unknown_routes_and_wrong_methods_answer_envelopes() {
    let fixture = Fixture::new().await;
    for uri in ["/nothing", "/api/v1/nothing", "/api/v1/companies/a/b/c"] {
        let reply = fixture.send(get(uri)).await;
        assert_envelope_error(&reply, StatusCode::NOT_FOUND, "NOT_FOUND");
    }
    // The gate comes first on a path that exists: who asks is settled before what the path
    // takes, so a caller without credentials is told to sign in, not which methods there are.
    let anonymous = Request::builder().method(Method::DELETE).uri(COMPANIES).body(Body::empty());
    let reply = fixture.send(anonymous.unwrap()).await;
    assert_envelope_error(&reply, StatusCode::UNAUTHORIZED, "UNAUTHENTICATED");
    let user = fixture.user("ana@example.com", &[]).await;
    let reply = fixture.call(&user, (Method::DELETE, COMPANIES), None).await;
    assert_envelope_error(&reply, StatusCode::METHOD_NOT_ALLOWED, "METHOD_NOT_ALLOWED");
    assert!(reply.header("allow").is_some_and(|allow| allow.contains("POST")), "{reply:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_client_request_id_is_kept_and_a_bad_one_replaced() {
    let fixture = Fixture::new().await;
    let with_id = |id: &str| Request::builder().uri("/healthz").header(REQUEST_ID_HEADER, id);
    let kept = fixture.send(with_id("client-123").body(Body::empty()).unwrap()).await;
    assert_eq!(kept.header(REQUEST_ID_HEADER), Some("client-123"));
    kept.assert_request_id_matches();
    let replaced = fixture.send(with_id("two words").body(Body::empty()).unwrap()).await;
    assert_ne!(replaced.header(REQUEST_ID_HEADER), Some("two words"));
    replaced.assert_request_id_matches();
    fixture.finish().await;
}

#[tokio::test]
async fn unreadable_bodies_are_bad_requests() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &["System Manager"]).await;
    for text in ["{\"company_name\": ", "[1, 2]", ""] {
        let mut sent = request(Some(&user), (Method::POST, COMPANIES), (None, Some("k")));
        *sent.body_mut() = Body::from(text);
        let reply = fixture.send(sent).await;
        assert_envelope_error(&reply, StatusCode::BAD_REQUEST, "BAD_REQUEST");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn an_oversized_body_is_413() {
    let config = Config { body_limit: 64, ..Config::default() };
    let fixture = Fixture::with_config(config).await;
    let user = fixture.user("ana@example.com", &["System Manager"]).await;
    let body = json!({ "company_name": "x".repeat(200), "abbr": "X", "country": US });
    let reply = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "big")).await;
    assert_envelope_error(&reply, StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
    fixture.finish().await;
}

#[tokio::test]
async fn refused_credentials_answer_an_envelope() {
    let fixture = Fixture::new().await;
    let bad = Request::builder()
        .uri(COMPANIES)
        .header(header::AUTHORIZATION, "Bearer kak_not_a_key")
        .header(erpcraft_server::TENANT_HEADER, TENANT_NAME)
        .body(Body::empty())
        .unwrap();
    let reply = fixture.send(bad).await;
    assert_envelope_error(&reply, StatusCode::UNAUTHORIZED, "UNAUTHENTICATED");
    assert!(reply.header("x-ratelimit-remaining").is_some());
    fixture.finish().await;
}

fn small_limits(unauthenticated: u32, authenticated: u32, writes: u32) -> Config {
    let rate_limits = RateLimits {
        unauthenticated_per_minute: unauthenticated,
        authenticated_per_minute: authenticated,
        writes_per_minute: writes,
    };
    Config { rate_limits, ..Config::default() }
}

fn assert_limited(reply: &common::Reply) {
    assert_envelope_error(reply, StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED");
    let retry_after: u64 = reply.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&retry_after), "{retry_after}");
    assert_eq!(reply.header("x-ratelimit-remaining"), Some("0"));
}

#[tokio::test]
async fn a_principal_over_its_limit_is_refused_until_the_window_ends() {
    let fixture = Fixture::with_config(small_limits(100, 3, 100)).await;
    let user = fixture.user("ana@example.com", &[]).await;
    for remaining in ["2", "1", "0"] {
        let reply = fixture.call(&user, (Method::GET, "/api/v1/currencies/USD"), None).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        assert_eq!(reply.header("x-ratelimit-limit"), Some("3"));
        assert_eq!(reply.header("x-ratelimit-remaining"), Some(remaining));
        assert!(reply.header("x-ratelimit-reset").is_some());
    }
    assert_limited(&fixture.call(&user, (Method::GET, "/api/v1/currencies/USD"), None).await);
    fixture.finish().await;
}

#[tokio::test]
async fn writes_have_their_own_tighter_limit() {
    let fixture = Fixture::with_config(small_limits(100, 100, 1)).await;
    let user = fixture.user("ana@example.com", &["System Manager"]).await;
    let patch = json!({ "tax_id": "T-1" });
    let path = (Method::PATCH, "/api/v1/companies/Test%20Co");
    let first = fixture.write(&user, path.clone(), (Some(&patch), "w1")).await;
    assert_eq!(first.status, StatusCode::OK, "{first:?}");
    assert_eq!(first.header("x-ratelimit-limit"), Some("1"));
    assert_limited(&fixture.write(&user, path, (Some(&patch), "w2")).await);
    let read = fixture.call(&user, (Method::GET, "/api/v1/companies/Test%20Co"), None).await;
    assert_eq!(read.status, StatusCode::OK, "reads still pass: {read:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn an_address_over_its_limit_is_refused_on_the_sign_in_routes() {
    let fixture = Fixture::with_config(small_limits(2, 100, 100)).await;
    let user = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "tenant": TENANT_NAME, "email": user.email, "password": PASSWORD });
    let sign_in = || request(None, (Method::POST, "/api/v1/auth/sign-in"), (Some(&body), None));
    for _ in 0..2 {
        let reply = fixture.send(sign_in()).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    }
    assert_limited(&fixture.send(sign_in()).await);
    fixture.finish().await;
}
