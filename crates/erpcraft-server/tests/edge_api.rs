// SPDX-License-Identifier: AGPL-3.0-only
//! What every response shares, against a real Postgres: the envelope and the request id on
//! success and on each error class (unknown route, wrong method, unreadable or oversized body,
//! refused credentials), the security headers, the rate limits reached with small configured
//! limits, and health and readiness, refused to a server whose role row-level security does not
//! bind. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use erpcraft_api::REQUEST_ID_HEADER;
use erpcraft_server::{
    AppState, Config, PoolSettings, RateLimits, TrustedProxies, app, connect_lazy,
};
use serde_json::{Value, json};
use tower::ServiceExt;

use common::{CLIENT, Fixture, PASSWORD, TENANT_NAME, US, request, send_to, tenant_header};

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
    let state = AppState::new(pool, Config::default()).unwrap();
    let router = app(state).layer(MockConnectInfo(CLIENT));
    let ready = router.clone().oneshot(get("/readyz")).await.unwrap();
    assert_eq!(ready.status(), StatusCode::SERVICE_UNAVAILABLE);
    // Liveness never asks the database, so a failover does not get the server restarted.
    let health = router.oneshot(get("/healthz")).await.unwrap();
    assert_eq!(health.status(), StatusCode::OK);
    fixture.finish().await;
}

#[tokio::test]
async fn a_server_connected_as_a_role_exempt_from_row_level_security_is_never_ready() {
    let fixture = Fixture::new().await;
    // The same database is ready for the fixture's app, which acts as the application role.
    let ready = fixture.send(get("/readyz")).await;
    assert_eq!(ready.status, StatusCode::OK, "{ready:?}");
    // The owner may not read sqlx's table of migrations, which readiness asks first: without this
    // it would be refused for that, not for being exempt.
    let grant = "GRANT SELECT ON _sqlx_migrations TO erpcraft_owner";
    sqlx::query(grant).execute(&fixture.db.pool).await.expect("let the owner read the migrations");
    // The test's login role is a superuser, and the tables' owner is exempt as their owner (#21).
    for role in [None, Some(common::db::OWNER_ROLE.to_owned())] {
        let settings = PoolSettings { role: role.clone(), ..PoolSettings::default() };
        let pool = connect_lazy(fixture.db.admin.clone().database(&fixture.db.name), &settings);
        let migrations: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await
            .expect("the role gets past the migration check");
        assert!(migrations > 0);
        let state = AppState::new(pool.clone(), Config::default()).unwrap();
        let router = app(state).layer(MockConnectInfo(CLIENT));
        let refused = send_to(&router, get("/readyz")).await;
        assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE, "{role:?}: {refused:?}");
        assert_envelope_error(&refused, StatusCode::SERVICE_UNAVAILABLE, "UNAVAILABLE");
        pool.close().await;
    }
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
        .header(erpcraft_server::TENANT_HEADER, tenant_header())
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

/// Tries of a rate-limit sequence before giving up. A try that straddles a minute boundary is
/// run again on a fresh bucket; two in a row would need a try to last a minute.
const WINDOW_TRIES: u8 = 3;

/// Whether `replies` all fell in one rate-limit window. Within a window the seconds to its end
/// (`X-RateLimit-Reset`) only fall, so a rise means a minute boundary passed between two
/// replies, and the counts after it started again.
fn in_one_window(replies: &[common::Reply]) -> bool {
    let resets: Vec<u64> = replies
        .iter()
        .map(|reply| reply.header("x-ratelimit-reset").expect("a gated reply").parse().unwrap())
        .collect();
    resets.windows(2).all(|pair| pair[1] <= pair[0])
}

/// Runs `sequence` (given the try's number, to pick a fresh bucket) until its replies fall in
/// one window, and returns them. Windows follow the database's clock in whole minutes, so a
/// test can't place itself in one; it notices a boundary instead, without sleeping.
async fn within_one_window<F, Fut>(mut sequence: F) -> Vec<common::Reply>
where
    F: FnMut(u8) -> Fut,
    Fut: std::future::Future<Output = Vec<common::Reply>>,
{
    for attempt in 0..WINDOW_TRIES {
        let replies = sequence(attempt).await;
        if in_one_window(&replies) {
            return replies;
        }
    }
    panic!("every try straddled a minute boundary");
}

#[tokio::test]
async fn a_principal_over_its_limit_is_refused_until_the_window_ends() {
    let fixture = Fixture::with_config(small_limits(100, 3, 100)).await;
    let shared = &fixture;
    let replies = within_one_window(move |attempt| async move {
        let user = shared.user(&format!("ana{attempt}@example.com"), &[]).await;
        let mut replies = Vec::new();
        for _ in 0..4 {
            replies.push(shared.call(&user, (Method::GET, "/api/v1/currencies/USD"), None).await);
        }
        replies
    })
    .await;
    let (allowed, over) = replies.split_at(3);
    for (reply, remaining) in allowed.iter().zip(["2", "1", "0"]) {
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        assert_eq!(reply.header("x-ratelimit-limit"), Some("3"));
        assert_eq!(reply.header("x-ratelimit-remaining"), Some(remaining));
    }
    assert_limited(&over[0]);
    fixture.finish().await;
}

#[tokio::test]
async fn writes_have_their_own_tighter_limit() {
    let fixture = Fixture::with_config(small_limits(100, 100, 1)).await;
    let shared = &fixture;
    let patch = json!({ "tax_id": "T-1" });
    let patch = &patch;
    let path = "/api/v1/companies/Test%20Co";
    let replies = within_one_window(move |attempt| async move {
        let user = shared.user(&format!("ana{attempt}@example.com"), &["System Manager"]).await;
        let first = shared.write(&user, (Method::PATCH, path), (Some(patch), "w1")).await;
        let second = shared.write(&user, (Method::PATCH, path), (Some(patch), "w2")).await;
        let read = shared.call(&user, (Method::GET, path), None).await;
        vec![first, second, read]
    })
    .await;
    assert_eq!(replies[0].status, StatusCode::OK, "{:?}", replies[0]);
    assert_eq!(replies[0].header("x-ratelimit-limit"), Some("1"));
    assert_limited(&replies[1]);
    assert_eq!(replies[2].status, StatusCode::OK, "reads still pass: {:?}", replies[2]);
    fixture.finish().await;
}

#[tokio::test]
async fn an_address_over_its_limit_is_refused_on_the_sign_in_routes() {
    let fixture = Fixture::with_config(small_limits(2, 100, 100)).await;
    let user = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "tenant": TENANT_NAME, "email": user.email, "password": PASSWORD });
    let (pool, body) = (&fixture.pool, &body);
    let replies = within_one_window(move |attempt| async move {
        // Each try comes from its own address, so it starts with an empty bucket.
        let host = Ipv4Addr::new(192, 0, 2, attempt.saturating_add(10));
        let address = SocketAddr::new(IpAddr::V4(host), 40_000);
        let state = AppState::new(pool.clone(), small_limits(2, 100, 100)).unwrap();
        let router = app(state).layer(MockConnectInfo(address));
        let mut replies = Vec::new();
        for _ in 0..3 {
            let sign_in = request(None, (Method::POST, "/api/v1/auth/sign-in"), (Some(body), None));
            replies.push(send_to(&router, sign_in).await);
        }
        replies
    })
    .await;
    for reply in &replies[..2] {
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    }
    assert_limited(&replies[2]);
    fixture.finish().await;
}

/// The address buckets the rate limits have counted, in order.
async fn address_buckets(fixture: &Fixture) -> Vec<String> {
    let sql = "SELECT bucket FROM api_rate_limits WHERE bucket LIKE 'address:%' ORDER BY bucket";
    sqlx::query_scalar(sql).fetch_all(&fixture.db.pool).await.unwrap()
}

/// A sign-in by `user` carrying `X-Forwarded-For: forwarded`.
fn sign_in_forwarded(user: &common::User, forwarded: &str) -> Request<Body> {
    let body = json!({ "tenant": TENANT_NAME, "email": user.email, "password": PASSWORD });
    let mut sign_in = request(None, (Method::POST, "/api/v1/auth/sign-in"), (Some(&body), None));
    let value = HeaderValue::from_str(forwarded).unwrap();
    sign_in.headers_mut().insert("x-forwarded-for", value);
    sign_in
}

#[tokio::test]
async fn behind_a_trusted_proxy_the_forwarded_client_is_counted_and_a_forged_entry_is_not() {
    let trusted_proxies: TrustedProxies = CLIENT.ip().to_string().parse().unwrap();
    let fixture = Fixture::with_config(Config { trusted_proxies, ..Config::default() }).await;
    let user = fixture.user("ana@example.com", &[]).await;
    // The client wrote the left-most entry; the trusted proxy appended the right-most.
    let reply = fixture.send(sign_in_forwarded(&user, "203.0.113.9, 198.51.100.7")).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    assert_eq!(address_buckets(&fixture).await, ["address:198.51.100.7"]);
    fixture.finish().await;
}

#[tokio::test]
async fn with_no_trusted_proxy_the_forwarded_header_is_ignored() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let reply = fixture.send(sign_in_forwarded(&user, "198.51.100.7")).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    assert_eq!(address_buckets(&fixture).await, [format!("address:{}", CLIENT.ip())]);
    fixture.finish().await;
}
