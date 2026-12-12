// SPDX-License-Identifier: AGPL-3.0-only
//! Idempotent writes against a real Postgres: a write without a key is refused; a retry with
//! the same key and request creates once and replays the same response; the same key with
//! another request is refused; two concurrent requests with one key run once, also when the
//! second is made to wait on the first's uncommitted key; a failed write leaves its key free;
//! keys are per user. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use erpcraft_server::REPLAYED_HEADER;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use common::{Fixture, TENANT, US, User, request, send_to};

const COMPANIES: &str = "/api/v1/companies";

fn company(name: &str, abbr: &str) -> Value {
    json!({ "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD" })
}

async fn manager(fixture: &Fixture, email: &str) -> User {
    fixture.user(email, &["System Manager"]).await
}

/// How many of the seeded tenant's companies are named `name`.
async fn companies_named(fixture: &Fixture, name: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM company WHERE tenant_id = $1 AND name = $2")
        .bind(TENANT)
        .bind(name)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap()
}

/// How many audit rows record the creation of a company.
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

#[tokio::test]
async fn a_write_without_a_usable_key_is_refused_and_changes_nothing() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture, "a@example.com").await;
    let body = company("Keyless", "KL");
    let missing = fixture.call(&user, (Method::POST, COMPANIES), Some(&body)).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST, "{missing:?}");
    assert_eq!(missing.code(), Some("IDEMPOTENCY_KEY_REQUIRED"));
    missing.assert_request_id_matches();
    let long = "k".repeat(129);
    let too_long = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), &long)).await;
    assert_eq!(too_long.code(), Some("IDEMPOTENCY_KEY_REQUIRED"));
    assert_eq!(companies_named(&fixture, "Keyless").await, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn a_retry_creates_once_and_replays_the_same_response() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture, "a@example.com").await;
    let body = company("Once Ltd", "OL");
    let first = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "once")).await;
    let again = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "once")).await;
    assert_eq!(first.status, StatusCode::CREATED, "{first:?}");
    assert_eq!(again.status, StatusCode::CREATED, "{again:?}");
    assert_eq!(first.body["data"], again.body["data"]);
    let location = header::LOCATION.as_str();
    assert_eq!(first.header(location), again.header(location));
    assert_eq!(first.header(REPLAYED_HEADER), None);
    assert_eq!(again.header(REPLAYED_HEADER), Some("true"));
    // The replay carries its own request id.
    again.assert_request_id_matches();
    assert_ne!(first.meta_request_id(), again.meta_request_id());
    assert_eq!(companies_named(&fixture, "Once Ltd").await, 1);
    assert_eq!(company_creations(&fixture).await, 1);
    fixture.finish().await;
}

#[tokio::test]
async fn the_same_key_with_another_request_is_refused() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture, "a@example.com").await;
    let first = company("First Ltd", "FL");
    let created = fixture.write(&user, (Method::POST, COMPANIES), (Some(&first), "k1")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let other = company("Second Ltd", "SL");
    let reused = fixture.write(&user, (Method::POST, COMPANIES), (Some(&other), "k1")).await;
    assert_eq!(reused.status, StatusCode::UNPROCESSABLE_ENTITY, "{reused:?}");
    assert_eq!(reused.code(), Some("IDEMPOTENCY_KEY_REUSED"));
    assert_eq!(companies_named(&fixture, "Second Ltd").await, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn two_concurrent_requests_with_one_key_run_once() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture, "a@example.com").await;
    let body = company("Race Ltd", "RL");
    let make = || request(Some(&user), (Method::POST, COMPANIES), (Some(&body), Some("race")));
    let (one, two) = tokio::join!(fixture.send(make()), fixture.send(make()));
    assert_eq!((one.status, two.status), (StatusCode::CREATED, StatusCode::CREATED));
    let replays =
        [&one, &two].iter().filter(|reply| reply.header(REPLAYED_HEADER).is_some()).count();
    assert_eq!(replays, 1, "{one:?} {two:?}");
    assert_eq!(one.body["data"], two.body["data"]);
    assert_eq!(companies_named(&fixture, "Race Ltd").await, 1);
    assert_eq!(company_creations(&fixture).await, 1);
    fixture.finish().await;
}

#[tokio::test]
async fn a_failed_write_is_not_stored_and_leaves_its_key_free() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture, "a@example.com").await;
    let incomplete = json!({ "company_name": "Half Ltd" });
    let path = (Method::POST, COMPANIES);
    let failed = fixture.write(&user, path.clone(), (Some(&incomplete), "half")).await;
    assert_eq!(failed.status, StatusCode::UNPROCESSABLE_ENTITY, "{failed:?}");
    assert_eq!(failed.code(), Some("VALIDATION_FAILED"));
    let again = fixture.write(&user, path.clone(), (Some(&incomplete), "half")).await;
    assert_eq!(again.header(REPLAYED_HEADER), None);
    // The key answered nothing, so a corrected request may take it.
    let fixed = company("Half Ltd", "HL");
    let created = fixture.write(&user, path, (Some(&fixed), "half")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_retried_delete_replays_its_204() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture, "a@example.com").await;
    let body = company("Brief Ltd", "BL");
    fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "make")).await;
    let path = (Method::DELETE, "/api/v1/companies/Brief%20Ltd");
    let first = fixture.write(&user, path.clone(), (None, "drop")).await;
    let again = fixture.write(&user, path, (None, "drop")).await;
    assert_eq!((first.status, again.status), (StatusCode::NO_CONTENT, StatusCode::NO_CONTENT));
    assert_eq!(again.header(REPLAYED_HEADER), Some("true"));
    fixture.finish().await;
}

#[tokio::test]
async fn keys_belong_to_one_user() {
    let fixture = Fixture::new().await;
    let ana = manager(&fixture, "ana@example.com").await;
    let bea = manager(&fixture, "bea@example.com").await;
    let mine = company("Ana Ltd", "AN");
    let theirs = company("Bea Ltd", "BE");
    let one = fixture.write(&ana, (Method::POST, COMPANIES), (Some(&mine), "shared")).await;
    let two = fixture.write(&bea, (Method::POST, COMPANIES), (Some(&theirs), "shared")).await;
    assert_eq!((one.status, two.status), (StatusCode::CREATED, StatusCode::CREATED));
    assert_eq!(two.header(REPLAYED_HEADER), None);
    fixture.finish().await;
}

/// How often the test looks for requests waiting on a lock, and how long between looks.
const LOOKS: u32 = 200;
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// How many of the app's connections are waiting on a lock right now.
async fn app_connections_waiting(fixture: &Fixture) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity \
          WHERE datname = current_database() \
            AND application_name = 'erpcraft-server' \
            AND wait_event_type = 'Lock'",
    )
    .fetch_one(&fixture.db.pool)
    .await
    .unwrap()
}

/// Waits until `count` of the app's connections wait on a lock.
async fn until_waiting(fixture: &Fixture, count: i64) {
    for _ in 0..LOOKS {
        if app_connections_waiting(fixture).await >= count {
            return;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    panic!("{count} requests never came to wait on a lock");
}

/// Sends `request` through `router` on a task of its own.
fn spawn_send(router: Router, request: Request<Body>) -> JoinHandle<common::Reply> {
    tokio::spawn(async move { send_to(&router, request).await })
}

#[tokio::test]
async fn a_request_waiting_on_another_with_its_key_replays_its_response() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture, "a@example.com").await;
    let body = company("Held Ltd", "HD");
    let make = || request(Some(&user), (Method::POST, COMPANIES), (Some(&body), Some("held")));
    // Holds every insert into `company` back, so the first request stops after it claimed
    // the key, inside its transaction, with the key's row not yet committed.
    let mut gate = fixture.db.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE company IN SHARE MODE").execute(&mut *gate).await.unwrap();
    let first = spawn_send(fixture.router.clone(), make());
    until_waiting(&fixture, 1).await;
    // The second request's claim now waits on the first's uncommitted row.
    let second = spawn_send(fixture.router.clone(), make());
    until_waiting(&fixture, 2).await;
    gate.commit().await.unwrap();
    let (first, second) = (first.await.unwrap(), second.await.unwrap());

    // The README's promise: the second fails its serializable insert once the first commits,
    // and its retry replays the first's response. One write, two equal answers.
    assert_eq!((first.status, second.status), (StatusCode::CREATED, StatusCode::CREATED));
    assert_eq!(first.header(REPLAYED_HEADER), None, "{first:?}");
    assert_eq!(second.header(REPLAYED_HEADER), Some("true"), "{second:?}");
    assert_eq!(first.body["data"], second.body["data"]);
    let location = header::LOCATION.as_str();
    assert_eq!(first.header(location), second.header(location));
    assert_eq!(companies_named(&fixture, "Held Ltd").await, 1);
    assert_eq!(company_creations(&fixture).await, 1);
    fixture.finish().await;
}
