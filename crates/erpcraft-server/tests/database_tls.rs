// SPDX-License-Identifier: AGPL-3.0-only
//! The server's database connection over TLS, against a real Postgres that takes TLS (#47). Each
//! test builds the server's pool the way the binary does (`database_options`, then
//! `connect_lazy` with the server's pool settings, acting as the application role) from a URL
//! naming its `sslmode`, and asks `/readyz`:
//!
//! - `sslmode=require` connects, the session is encrypted, and the server is ready;
//! - `sslmode=verify-full` with the test's certificate authority as `sslrootcert` does the same;
//! - `verify-full` to another name of the same server, one the certificate does not cover, is
//!   refused, though `require` to that name connects (so the name is the only thing wrong);
//! - `verify-full` against an authority that did not sign the certificate is refused.
//!
//! A refused connection is sqlx's TLS error, and `/readyz` then answers `503 UNAVAILABLE` with
//! the generic message: nothing of the certificate, the names or the paths in the body.
//!
//! What it needs besides `ERPCRAFT_TEST_DATABASE_URL` (whose host must be a name the server's
//! certificate covers):
//!
//! - `ERPCRAFT_TEST_TLS_CA`: the PEM file of the authority that signed the server's certificate;
//! - `ERPCRAFT_TEST_TLS_UNTRUSTED_CA`: the PEM file of an authority that did not;
//! - `ERPCRAFT_TEST_TLS_OTHER_HOST`: another name or address of the same server that the
//!   certificate does not name (CI's certificate names `localhost` only, and this is
//!   `127.0.0.1`).
//!
//! Without them each test says it was skipped and passes, so a developer's run against a plain
//! Postgres stays green. `ERPCRAFT_TEST_TLS_REQUIRED` turns a skip into a failure: CI sets it on
//! the step that runs this test after making the certificates (`docs/ci.md`). Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, StatusCode};
use erpcraft_server::{AppState, Config, PoolSettings, app, connect_lazy, database_options};
use sqlx::postgres::PgPool;
use url::Url;

use common::db::DATABASE_URL_VAR;
use common::{APP_ROLE, CLIENT, Reply, TestDb, request, send_to};

/// The trusted authority's PEM file.
const CA_VAR: &str = "ERPCRAFT_TEST_TLS_CA";

/// An authority's PEM file that did not sign the server's certificate.
const UNTRUSTED_CA_VAR: &str = "ERPCRAFT_TEST_TLS_UNTRUSTED_CA";

/// Another name of the same server, not covered by its certificate.
const OTHER_HOST_VAR: &str = "ERPCRAFT_TEST_TLS_OTHER_HOST";

/// Set (to anything but nothing) where the test must run: a missing variable then fails it.
const REQUIRED_VAR: &str = "ERPCRAFT_TEST_TLS_REQUIRED";

/// The URL parameters sqlx reads for TLS, dropped from the test database's URL before the
/// test's own are added (sqlx's aliases included).
const TLS_PARAMETERS: [&str; 5] = ["sslmode", "ssl-mode", "sslrootcert", "ssl-root-cert", "ssl-ca"];

/// The backend process of the session asking.
const BACKEND_PID: &str = "SELECT pg_backend_pid()";

/// Whether the session of a backend process is encrypted. `pg_stat_ssl` shows a session's row
/// only to a superuser, a member of `pg_read_all_stats` or the session's own role, and the
/// server's sessions act as the application role, so the administrator asks.
const OVER_TLS: &str = "SELECT ssl FROM pg_stat_ssl WHERE pid = $1";

/// Words that would give a certificate's details away; none may be in a refusal's body
/// (compared in lower case).
const CERTIFICATE_WORDS: [&str; 9] =
    ["certificate", "x509", "verify", "hostname", "issuer", "subject", "ssl", "tls", "cn="];

/// The variables of the test, all set.
struct TlsSetup {
    trusted_ca: String,
    untrusted_ca: String,
    other_host: String,
}

/// How the server is told to connect: the host (the test database URL's when `None`), the
/// `sslmode` and the `sslrootcert`.
struct Connection<'a> {
    host: Option<&'a str>,
    mode: &'static str,
    root: Option<&'a str>,
}

/// A variable's value, `None` when unset or empty.
fn read_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The test's variables, or `None` (after saying the test was skipped) when one is missing.
/// Fails instead when [`REQUIRED_VAR`] is set.
fn tls_setup() -> Option<TlsSetup> {
    match (read_var(CA_VAR), read_var(UNTRUSTED_CA_VAR), read_var(OTHER_HOST_VAR)) {
        (Some(trusted_ca), Some(untrusted_ca), Some(other_host)) => {
            Some(TlsSetup { trusted_ca, untrusted_ca, other_host })
        }
        _ => {
            assert!(
                read_var(REQUIRED_VAR).is_none(),
                "{REQUIRED_VAR} is set, so {CA_VAR}, {UNTRUSTED_CA_VAR} and {OTHER_HOST_VAR} must \
                 be set too"
            );
            eprintln!(
                "skipped: no Postgres with TLS configured (set {CA_VAR}, {UNTRUSTED_CA_VAR} and \
                 {OTHER_HOST_VAR}; docs/ci.md)"
            );
            None
        }
    }
}

/// The URL of database `database` on the test cluster, connecting as `connection` says.
fn server_url(database: &str, connection: &Connection<'_>) -> String {
    let base = std::env::var(DATABASE_URL_VAR)
        .unwrap_or_else(|_| panic!("set {DATABASE_URL_VAR} to the test cluster's URL"));
    let mut url = Url::parse(&base).expect("parse the test database URL");
    if let Some(host) = connection.host {
        url.set_host(Some(host)).expect("put the other host in the URL");
    }
    url.set_path(&format!("/{database}"));
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !TLS_PARAMETERS.contains(&name.as_ref()))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    {
        let mut query = url.query_pairs_mut();
        query.clear();
        query.extend_pairs(&kept);
        query.append_pair("sslmode", connection.mode);
        if let Some(root) = connection.root {
            query.append_pair("sslrootcert", root);
        }
    }
    url.into()
}

/// The server's pool for `url`, built as the binary builds it, acting as the application role.
fn server_pool(url: &str) -> PgPool {
    let options = database_options(url, None).expect("the server takes the URL");
    let settings = PoolSettings { role: Some(APP_ROLE.to_owned()), ..PoolSettings::default() };
    connect_lazy(options, &settings)
}

/// What `/readyz` answers for an app over `pool`.
async fn readiness(pool: &PgPool) -> Reply {
    let state = AppState::new(pool.clone(), Config::default()).expect("build the app state");
    let router = app(state).layer(MockConnectInfo(CLIENT));
    send_to(&router, request(None, (Method::GET, "/readyz"), (None, None))).await
}

/// Checks the server connecting to `db` as `connection` says is ready, over TLS.
async fn assert_ready_over_tls(db: &TestDb, connection: &Connection<'_>) {
    let pool = server_pool(&server_url(&db.name, connection));
    let ready = readiness(&pool).await;
    assert_eq!(ready.status, StatusCode::OK, "{}: {ready:?}", connection.mode);
    assert!(is_over_tls(db, &pool).await, "{}: the server's session is encrypted", connection.mode);
    pool.close().await;
}

/// Whether a session of the server's `pool` is encrypted: one connection is held while the
/// test database's administrator looks its backend up in `pg_stat_ssl`.
async fn is_over_tls(db: &TestDb, pool: &PgPool) -> bool {
    let mut held = pool.acquire().await.expect("the server's pool connects");
    let pid: i32 =
        sqlx::query_scalar(BACKEND_PID).fetch_one(&mut *held).await.expect("read the backend pid");
    let over_tls: bool = sqlx::query_scalar(OVER_TLS)
        .bind(pid)
        .fetch_one(&db.pool)
        .await
        .expect("the administrator sees the server's session");
    drop(held);
    over_tls
}

/// Checks the server connecting to `db` as `connection` says is refused by TLS, and `/readyz`
/// says only that the database is out of reach.
async fn assert_refused(db: &TestDb, connection: &Connection<'_>, setup: &TlsSetup) {
    let pool = server_pool(&server_url(&db.name, connection));
    let Err(error) = pool.acquire().await else {
        panic!("{}: the connection was taken", connection.mode);
    };
    assert!(matches!(error, sqlx::Error::Tls(_)), "refused by TLS, not otherwise: {error:?}");
    let refused = readiness(&pool).await;
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE, "{refused:?}");
    assert_eq!(refused.code(), Some("UNAVAILABLE"), "{refused:?}");
    refused.assert_request_id_matches();
    let body = refused.body.to_string().to_lowercase();
    let given = [setup.trusted_ca.as_str(), setup.untrusted_ca.as_str(), setup.other_host.as_str()];
    for detail in CERTIFICATE_WORDS.into_iter().chain(given) {
        assert!(!body.contains(&detail.to_lowercase()), "{detail:?} is in the body: {body}");
    }
    pool.close().await;
}

#[tokio::test]
async fn require_connects_over_tls_and_the_server_is_ready() {
    let Some(_setup) = tls_setup() else { return };
    let db = TestDb::new().await;
    assert_ready_over_tls(&db, &Connection { host: None, mode: "require", root: None }).await;
    db.drop_db().await;
}

#[tokio::test]
async fn verify_full_against_the_test_authority_connects_and_the_server_is_ready() {
    let Some(setup) = tls_setup() else { return };
    let db = TestDb::new().await;
    let connection =
        Connection { host: None, mode: "verify-full", root: Some(setup.trusted_ca.as_str()) };
    assert_ready_over_tls(&db, &connection).await;
    db.drop_db().await;
}

#[tokio::test]
async fn verify_full_to_a_name_the_certificate_does_not_cover_is_refused() {
    let Some(setup) = tls_setup() else { return };
    let db = TestDb::new().await;
    let other = Some(setup.other_host.as_str());
    // The other name reaches the same server: without checking names, it connects.
    assert_ready_over_tls(&db, &Connection { host: other, mode: "require", root: None }).await;
    let connection =
        Connection { host: other, mode: "verify-full", root: Some(setup.trusted_ca.as_str()) };
    assert_refused(&db, &connection, &setup).await;
    db.drop_db().await;
}

#[tokio::test]
async fn verify_full_against_an_authority_the_client_does_not_trust_is_refused() {
    let Some(setup) = tls_setup() else { return };
    let db = TestDb::new().await;
    let connection =
        Connection { host: None, mode: "verify-full", root: Some(setup.untrusted_ca.as_str()) };
    assert_refused(&db, &connection, &setup).await;
    db.drop_db().await;
}
