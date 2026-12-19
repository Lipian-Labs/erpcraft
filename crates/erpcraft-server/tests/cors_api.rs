// SPDX-License-Identifier: AGPL-3.0-only
//! What the server answers a browser on another origin, through the router in-process: no CORS
//! header at all when no origin is configured; for a listed origin a preflight answered with
//! exactly the methods and headers erpcraft-client uses and an answer exposing the headers it
//! reads; for an origin not listed the request served but nothing that lets a page read it. No
//! Postgres: preflights and the health route never reach the database, so the app runs over a
//! pool that is never connected.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use erpcraft_server::{AppState, Config, CorsConfig, PoolSettings, app, connect_lazy};
use sqlx::postgres::PgConnectOptions;
use tower::ServiceExt;

/// The origin the configuration lists, as the browser test's page has it.
const LISTED: &str = "http://127.0.0.1:8000";
/// An origin the configuration does not list.
const UNLISTED: &str = "https://elsewhere.example";
/// A record route a page writes to.
const COMPANIES: &str = "/api/v1/companies";
/// The address every request comes from.
const CLIENT: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7)), 40_000);
/// The headers a keyed, signed `POST` from erpcraft-client asks a preflight for.
const REQUESTED_HEADERS: &str = "authorization,content-type,idempotency-key,x-tenant";
/// A port nothing listens on, so the pool never reaches a database.
const NO_DATABASE_PORT: u16 = 1;

/// The app over a pool that is never connected, with `cors`.
fn router(cors: CorsConfig) -> Router {
    let options = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(NO_DATABASE_PORT)
        .database("erpcraft_cors_test_no_database");
    let pool = connect_lazy(options, &PoolSettings::default());
    let state = AppState::new(pool, Config { cors, ..Config::default() }).unwrap();
    app(state).layer(MockConnectInfo(CLIENT))
}

fn listed() -> CorsConfig {
    CorsConfig::new([LISTED, "https://erp.example.com"]).unwrap()
}

/// A preflight from `origin` for a signed, keyed `POST` with a JSON body to `path`.
fn preflight_to(origin: &str, path: &str) -> Request<Body> {
    Request::builder()
        .method(Method::OPTIONS)
        .uri(path)
        .header("origin", origin)
        .header("access-control-request-method", "POST")
        .header("access-control-request-headers", REQUESTED_HEADERS)
        .body(Body::empty())
        .unwrap()
}

/// A preflight from `origin` for a write to the record route.
fn preflight(origin: &str) -> Request<Body> {
    preflight_to(origin, COMPANIES)
}

/// A plain `GET /healthz` from `origin`.
fn health_from(origin: &str) -> Request<Body> {
    Request::builder().uri("/healthz").header("origin", origin).body(Body::empty()).unwrap()
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap) {
    let response = router.clone().oneshot(request).await.unwrap();
    (response.status(), response.headers().clone())
}

/// The comma-separated entries of header `name`, in lower case.
fn entries(headers: &HeaderMap, name: &str) -> Vec<String> {
    let text = headers.get(name).map(|value| value.to_str().unwrap().to_ascii_lowercase());
    let text = text.unwrap_or_default();
    text.split(',').map(str::trim).filter(|entry| !entry.is_empty()).map(str::to_owned).collect()
}

fn assert_no_cors_header(headers: &HeaderMap) {
    let cors: Vec<_> =
        headers.keys().filter(|name| name.as_str().starts_with("access-control-")).collect();
    assert!(cors.is_empty(), "{headers:?}");
}

#[tokio::test]
async fn no_cors_header_is_sent_when_no_origin_is_configured() {
    let router = router(CorsConfig::default());
    let (status, headers) = send(&router, health_from(LISTED)).await;
    assert_eq!(status, StatusCode::OK);
    assert_no_cors_header(&headers);
    // The preflight reaches the routes as any OPTIONS would, and is refused there (the health
    // route, which no gate counts in the database: the record routes' gate would wait for it).
    let (status, headers) = send(&router, preflight_to(LISTED, "/healthz")).await;
    assert!(status.is_client_error(), "{status}");
    assert_no_cors_header(&headers);
}

#[tokio::test]
async fn a_preflight_from_a_listed_origin_allows_what_the_client_sends() {
    let router = router(listed());
    let (status, headers) = send(&router, preflight(LISTED)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(entries(&headers, "access-control-allow-origin"), [LISTED]);
    let methods = entries(&headers, "access-control-allow-methods");
    assert_eq!(methods, ["get", "post", "put", "patch", "delete"]);
    let allowed = entries(&headers, "access-control-allow-headers");
    let expected = [
        "authorization",
        "content-type",
        "if-match",
        "x-tenant",
        "idempotency-key",
        "x-request-id",
    ];
    assert_eq!(allowed, expected);
    assert_eq!(entries(&headers, "access-control-max-age"), ["600"]);
    // A bearer token, never a cookie: no credentials mode.
    assert!(headers.get("access-control-allow-credentials").is_none(), "{headers:?}");
    assert!(entries(&headers, "vary").contains(&"origin".to_owned()), "{headers:?}");
}

#[tokio::test]
async fn an_answer_to_a_listed_origin_exposes_the_headers_the_client_reads() {
    let router = router(listed());
    let (status, headers) = send(&router, health_from("https://erp.example.com")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(entries(&headers, "access-control-allow-origin"), ["https://erp.example.com"]);
    let exposed = entries(&headers, "access-control-expose-headers");
    let expected = [
        "etag",
        "location",
        "x-request-id",
        "idempotency-replayed",
        "retry-after",
        "x-ratelimit-limit",
        "x-ratelimit-remaining",
        "x-ratelimit-reset",
        "content-disposition",
    ];
    assert_eq!(exposed, expected);
    assert!(headers.get("access-control-allow-credentials").is_none(), "{headers:?}");
    // The edge layer's own headers are still there under the CORS layer.
    assert!(headers.get("x-request-id").is_some(), "{headers:?}");
}

#[tokio::test]
async fn an_origin_not_listed_is_served_but_given_nothing_a_page_could_read() {
    let router = router(listed());
    let (status, headers) = send(&router, health_from(UNLISTED)).await;
    assert_eq!(status, StatusCode::OK);
    // tower-http writes the expose list on every answer once the layer is on; without
    // `access-control-allow-origin` a page of this origin reads nothing, the list included.
    assert!(headers.get("access-control-allow-origin").is_none(), "{headers:?}");
    assert!(headers.get("access-control-allow-credentials").is_none(), "{headers:?}");
    let (_, headers) = send(&router, preflight(UNLISTED)).await;
    assert!(headers.get("access-control-allow-origin").is_none(), "{headers:?}");
    assert!(headers.get("access-control-allow-credentials").is_none(), "{headers:?}");
    // A listed origin's name inside another origin is not that origin.
    let (_, headers) = send(&router, preflight("http://127.0.0.1:8000.elsewhere.example")).await;
    assert!(headers.get("access-control-allow-origin").is_none(), "{headers:?}");
}
