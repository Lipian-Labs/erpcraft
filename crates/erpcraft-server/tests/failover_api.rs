// SPDX-License-Identifier: AGPL-3.0-only
//! A write whose database session dies mid-write, as in a failover, against a real Postgres: the
//! session is ended after the write claimed its idempotency key, made its change and stored its
//! response, before its commit. The client is told `503 UNAVAILABLE`, nothing of the write is
//! visible and the key is not left claimed; the same request with the same key then writes once
//! (one company, one audit row), and a third send replays that answer. Built only with
//! `--features postgres-tests`.
//!
//! How the write is held before its commit, from the test alone (no hook in the server): a
//! trigger the test adds to the idempotency key table fires when a response is stored on a key,
//! the write's last statement before its commit, and takes a row lock on a table of the test's
//! own; a second connection holds that row, so the write waits there. The test looks in
//! `pg_stat_activity` until the server's session waits on the lock, ends that session with
//! `pg_terminate_backend`, then lets the row go. Every wait is a bounded poll of the database's
//! own state; none is a sleep standing in for an event.
//!
//! What the server answers was read from the code: the dying session sends `57P01`
//! (admin_shutdown), or the socket closes first (an I/O error), on the response's save; neither
//! is a serialization failure, so the write is not retried, and both are "the database out of
//! reach" (`db/sqlstate.rs`, `is_unavailable`), answered `503 UNAVAILABLE`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode, header};
use erpcraft_server::REPLAYED_HEADER;
use serde_json::json;

use common::{Fixture, TENANT, US, User, request, send_to};

const COMPANIES: &str = "/api/v1/companies";
const COMPANY_NAME: &str = "Failover Ltd";
const KEY: &str = "failover-1";

/// How often the test looks for the server's session waiting on the gate, and how long between
/// looks.
const LOOKS: u32 = 200;
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// The gate, made by the test as the superuser: a table of one row, and a trigger that makes a
/// write lock that row when it stores a response on its idempotency key (the key function's
/// `UPDATE`, the write's last statement before `COMMIT`). The function runs as its owner, so the
/// application role needs no right on the table.
const GATE: &str = "\
    CREATE TABLE failover_gate (id integer PRIMARY KEY); \
    INSERT INTO failover_gate VALUES (1); \
    CREATE FUNCTION failover_gate_wait() RETURNS trigger \
        LANGUAGE plpgsql SECURITY DEFINER SET search_path FROM CURRENT \
    AS $$ \
    BEGIN \
        PERFORM 1 FROM failover_gate WHERE id = 1 FOR UPDATE; \
        RETURN NULL; \
    END; \
    $$; \
    GRANT EXECUTE ON FUNCTION failover_gate_wait() TO erpcraft_app; \
    CREATE TRIGGER failover_gate_before_commit \
        AFTER UPDATE ON api_idempotency_keys \
        FOR EACH ROW \
        WHEN (OLD.response_status IS NULL AND NEW.response_status IS NOT NULL) \
        EXECUTE FUNCTION failover_gate_wait();";

/// The server's sessions waiting on a lock while storing a response.
const WAITING_AT_THE_GATE: &str = "\
    SELECT pid FROM pg_stat_activity \
     WHERE datname = current_database() \
       AND application_name = 'erpcraft-server' \
       AND wait_event_type = 'Lock' \
       AND query LIKE '%api_save_idempotency_response%'";

/// The company's create request with the test's key.
fn create(user: &User) -> axum::http::Request<axum::body::Body> {
    let body = json!({
        "company_name": COMPANY_NAME, "abbr": "FO", "country": US, "default_currency": "USD",
    });
    request(Some(user), (Method::POST, COMPANIES), (Some(&body), Some(KEY)))
}

/// The pid of the server's session once it waits at the gate.
async fn session_at_the_gate(fixture: &Fixture) -> i32 {
    for _ in 0..LOOKS {
        let waiting: Option<i32> = sqlx::query_scalar(WAITING_AT_THE_GATE)
            .fetch_optional(&fixture.db.pool)
            .await
            .unwrap();
        if let Some(pid) = waiting {
            return pid;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    panic!("the write never came to wait at the gate");
}

/// Rows of the test's key, answered or not.
async fn key_rows(fixture: &Fixture) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM api_idempotency_keys WHERE tenant_id = $1 AND idempotency_key = $2",
    )
    .bind(TENANT)
    .bind(KEY)
    .fetch_one(&fixture.db.pool)
    .await
    .unwrap()
}

/// The audit rows of companies created in the tenant.
async fn company_creations(fixture: &Fixture) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM audit_log \
          WHERE tenant_id = $1 AND record_type = 'company' AND operation = 'create'",
    )
    .bind(TENANT)
    .fetch_one(&fixture.db.pool)
    .await
    .unwrap()
}

/// Companies of the tenant named [`COMPANY_NAME`].
async fn companies_named(fixture: &Fixture) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM company WHERE tenant_id = $1 AND name = $2")
        .bind(TENANT)
        .bind(COMPANY_NAME)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap()
}

/// Sends the create as `user` with the gate closed, ends the server's session once it waits
/// there, opens the gate, and returns what the client was told.
async fn create_with_its_session_ended(fixture: &Fixture, user: &User) -> common::Reply {
    let mut holder = fixture.db.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM failover_gate WHERE id = 1 FOR UPDATE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let router = fixture.router.clone();
    let request = create(user);
    let pending = tokio::spawn(async move { send_to(&router, request).await });
    let pid = session_at_the_gate(fixture).await;
    let ended: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1)")
        .bind(pid)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap();
    assert!(ended, "the server's session {pid} was ended");
    holder.rollback().await.unwrap();
    pending.await.unwrap()
}

#[tokio::test]
async fn a_session_ended_before_commit_leaves_nothing_and_the_retry_writes_once() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &["System Manager"]).await;
    sqlx::raw_sql(GATE).execute(&fixture.db.pool).await.unwrap();

    let lost = create_with_its_session_ended(&fixture, &user).await;

    assert_eq!(lost.status, StatusCode::SERVICE_UNAVAILABLE, "{lost:?}");
    assert_eq!(lost.code(), Some("UNAVAILABLE"));
    lost.assert_request_id_matches();
    assert_eq!(companies_named(&fixture).await, 0, "the change rolled back with the session");
    assert_eq!(company_creations(&fixture).await, 0);
    assert_eq!(key_rows(&fixture).await, 0, "the key is not left claimed");

    let retried = fixture.send(create(&user)).await;
    assert_eq!(retried.status, StatusCode::CREATED, "{retried:?}");
    assert_eq!(retried.header(REPLAYED_HEADER), None, "{retried:?}");
    assert_eq!(companies_named(&fixture).await, 1);
    assert_eq!(company_creations(&fixture).await, 1);

    let replayed = fixture.send(create(&user)).await;
    assert_eq!(replayed.status, StatusCode::CREATED, "{replayed:?}");
    assert_eq!(replayed.header(REPLAYED_HEADER), Some("true"), "{replayed:?}");
    assert_eq!(replayed.body["data"], retried.body["data"]);
    let location = header::LOCATION.as_str();
    assert_eq!(replayed.header(location), retried.header(location));
    assert_eq!(companies_named(&fixture).await, 1);
    assert_eq!(company_creations(&fixture).await, 1);
    assert_eq!(key_rows(&fixture).await, 1);
    fixture.finish().await;
}
