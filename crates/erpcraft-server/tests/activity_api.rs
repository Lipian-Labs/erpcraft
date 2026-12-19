// SPDX-License-Identifier: AGPL-3.0-only
//! A user's activity route against a real Postgres (#26): users read their own rows, newest first,
//! by name and by id; a System Manager reads another's; a caller who may not read the user is
//! answered exactly as for a user that does not exist; rows of records the caller may not read
//! are left out while pages stay full; paging with the cursor; filters, bad limits and a cursor
//! from another user's activity refused.
//! Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::{COMPANY, Fixture, OTHER_COMPANY, US, User};

const COMPANIES: &str = "/api/v1/companies";

/// The activity path of the user `email`, by name.
fn activity_path(email: &str) -> String {
    format!("/api/v1/users/{}/activity", email.replace('@', "%40"))
}

/// The activity path of `user`, by id.
fn activity_by_id(user: &User) -> String {
    format!("/api/v1/users/by-id/{}/activity", user.principal.user_id.0)
}

async fn manager(fixture: &Fixture) -> User {
    fixture.user("manager@example.com", &["System Manager"]).await
}

async fn worker(fixture: &Fixture) -> User {
    fixture.user("worker@example.com", &["Accounts Manager"]).await
}

/// Sets company `id`'s tax id to `tax_id` as `user`, under idempotency key `key`.
async fn set_tax_id(fixture: &Fixture, user: &User, (id, tax_id, key): (i64, &str, &str)) {
    let path = format!("{COMPANIES}/by-id/{id}");
    let patch = json!({ "tax_id": tax_id });
    let changed = fixture.write(user, (Method::PATCH, &path), (Some(&patch), key)).await;
    assert_eq!(changed.status, StatusCode::OK, "{changed:?}");
}

fn entries(reply: &common::Reply) -> &Vec<Value> {
    reply.body["data"].as_array().expect("an activity's data is an array")
}

/// Each row's operation, record type and record id.
fn rows(reply: &common::Reply) -> Vec<(String, String, i64)> {
    entries(reply)
        .iter()
        .map(|entry| {
            let operation = entry["operation"].as_str().unwrap().to_owned();
            let record_type = entry["record_type"].as_str().unwrap().to_owned();
            (operation, record_type, entry["record_id"].as_i64().unwrap())
        })
        .collect()
}

fn change_of(id: i64) -> (String, String, i64) {
    ("change".to_owned(), "company".to_owned(), id)
}

#[tokio::test]
async fn users_read_their_own_activity_by_name_and_by_id() {
    let fixture = Fixture::new().await;
    let worker = worker(&fixture).await;
    let body = json!({ "company_name": "Act Ltd", "abbr": "AL", "country": US,
        "default_currency": "USD" });
    let created = fixture.write(&worker, (Method::POST, COMPANIES), (Some(&body), "create")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let id = fixture.company_id("Act Ltd").await.unwrap();
    set_tax_id(&fixture, &worker, (id, "T-1", "change")).await;

    let by_name = fixture.call(&worker, (Method::GET, &activity_path(&worker.email)), None).await;
    assert_eq!(by_name.status, StatusCode::OK, "{by_name:?}");
    by_name.assert_request_id_matches();
    let created_row = ("create".to_owned(), "company".to_owned(), id);
    assert_eq!(rows(&by_name), [change_of(id), created_row]);
    let newest = &entries(&by_name)[0];
    let user_id = worker.principal.user_id.0;
    assert_eq!(newest["actor"], json!({ "kind": "user", "user_id": user_id }));
    assert_eq!(newest["record_name"], json!("Act Ltd"));
    assert_eq!(by_name.body["meta"]["has_more"], json!(false));
    assert_eq!(by_name.body["meta"]["cursor"], Value::Null);

    let by_id = fixture.call(&worker, (Method::GET, &activity_by_id(&worker)), None).await;
    assert_eq!(by_id.status, StatusCode::OK, "{by_id:?}");
    assert_eq!(by_id.body["data"], by_name.body["data"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_system_manager_reads_another_users_activity() {
    let fixture = Fixture::new().await;
    let worker = worker(&fixture).await;
    let manager = manager(&fixture).await;
    set_tax_id(&fixture, &worker, (COMPANY, "T-1", "worker-1")).await;
    set_tax_id(&fixture, &manager, (COMPANY, "T-2", "manager-1")).await;
    let path = activity_path(&worker.email);
    let read = fixture.call(&manager, (Method::GET, &path), None).await;
    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    // The manager's own change is not the worker's.
    assert_eq!(rows(&read), [change_of(COMPANY)]);
    let own = fixture.call(&worker, (Method::GET, &path), None).await;
    assert_eq!(read.body["data"], own.body["data"]);
    fixture.finish().await;
}

/// What a client is shown of a reply: status, error code and message.
fn shown(reply: &common::Reply) -> (StatusCode, Value, Value) {
    (reply.status, reply.body["error"]["code"].clone(), reply.body["error"]["message"].clone())
}

#[tokio::test]
async fn a_caller_who_may_not_read_the_user_is_told_it_is_missing() {
    let fixture = Fixture::new().await;
    let worker = worker(&fixture).await;
    let plain = fixture.user("plain@example.com", &["Accounts User"]).await;
    set_tax_id(&fixture, &worker, (COMPANY, "T-1", "worker-1")).await;
    let missing_path = activity_path("nobody@example.com");
    let missing = fixture.call(&plain, (Method::GET, &missing_path), None).await;
    assert_eq!((missing.status, missing.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
    let no_id = fixture.call(&plain, (Method::GET, "/api/v1/users/by-id/999999/activity"), None);
    assert_eq!(shown(&no_id.await), shown(&missing));
    for path in [activity_path(&worker.email), activity_by_id(&worker)] {
        let hidden = fixture.call(&plain, (Method::GET, &path), None).await;
        assert_eq!(shown(&hidden), shown(&missing), "{path}: {hidden:?}");
        hidden.assert_request_id_matches();
    }
    fixture.finish().await;
}

#[tokio::test]
async fn rows_of_records_the_caller_may_not_read_are_left_out_and_pages_stay_full() {
    let fixture = Fixture::new().await;
    let worker = worker(&fixture).await;
    let manager = manager(&fixture).await;
    let held = fixture.user("held@example.com", &["System Manager"]).await;
    fixture.restrict_to_company(&held, OTHER_COMPANY).await;
    set_tax_id(&fixture, &worker, (OTHER_COMPANY, "O-1", "step-1")).await;
    set_tax_id(&fixture, &worker, (COMPANY, "C-1", "step-2")).await;
    set_tax_id(&fixture, &worker, (OTHER_COMPANY, "O-2", "step-3")).await;
    let path = activity_path(&worker.email);

    let first_uri = format!("{path}?limit=1");
    let first = fixture.call(&held, (Method::GET, &first_uri), None).await;
    assert_eq!(first.status, StatusCode::OK, "{first:?}");
    assert_eq!(rows(&first), [change_of(OTHER_COMPANY)]);
    assert_eq!(first.body["meta"]["has_more"], json!(true));
    let cursor = first.body["meta"]["cursor"].as_str().unwrap();
    // The second page skips Test Co's row and is full with Other Co's older one; nothing older.
    let second_uri = format!("{path}?limit=1&cursor={cursor}");
    let second = fixture.call(&held, (Method::GET, &second_uri), None).await;
    assert_eq!(second.status, StatusCode::OK, "{second:?}");
    assert_eq!(rows(&second), [change_of(OTHER_COMPANY)]);
    assert_eq!(second.body["meta"]["has_more"], json!(false));
    assert_eq!(second.body["meta"]["cursor"], Value::Null);

    let all = fixture.call(&manager, (Method::GET, &path), None).await;
    let every_row = [change_of(OTHER_COMPANY), change_of(COMPANY), change_of(OTHER_COMPANY)];
    assert_eq!(rows(&all), every_row);
    fixture.finish().await;
}

#[tokio::test]
async fn filters_a_bad_cursor_or_a_bad_limit_are_a_bad_request() {
    let fixture = Fixture::new().await;
    let worker = worker(&fixture).await;
    let path = activity_path(&worker.email);
    let filters = "filters=%5B%7B%22field%22%3A%22tax_id%22%2C%22op%22%3A%22eq%22%2C%22value%22\
                   %3A%22T%22%7D%5D";
    for query in ["cursor=abc", "cursor=0", "limit=0", "limit=101", filters] {
        let uri = format!("{path}?{query}");
        let reply = fixture.call(&worker, (Method::GET, &uri), None).await;
        let bad = (StatusCode::BAD_REQUEST, Some("BAD_REQUEST"));
        assert_eq!((reply.status, reply.code()), bad, "{query}: {reply:?}");
    }
    let by_word = fixture.call(&worker, (Method::GET, "/api/v1/users/by-id/abc/activity"), None);
    assert_eq!(by_word.await.status, StatusCode::BAD_REQUEST);
    fixture.finish().await;
}

#[tokio::test]
async fn a_cursor_from_another_users_activity_is_refused_as_a_bad_one() {
    let fixture = Fixture::new().await;
    let worker = worker(&fixture).await;
    let manager = manager(&fixture).await;
    set_tax_id(&fixture, &worker, (COMPANY, "T-1", "worker-1")).await;
    set_tax_id(&fixture, &manager, (COMPANY, "T-2", "manager-1")).await;
    set_tax_id(&fixture, &manager, (COMPANY, "T-3", "manager-2")).await;
    let managers_uri = format!("{}?limit=1", activity_path(&manager.email));
    let managers = fixture.call(&manager, (Method::GET, &managers_uri), None).await;
    let cursor = managers.body["meta"]["cursor"].as_str().unwrap();

    let path = activity_path(&worker.email);
    let malformed = fixture.call(&worker, (Method::GET, &format!("{path}?cursor=abc")), None).await;
    for caller in [&worker, &manager] {
        let uri = format!("{path}?cursor={cursor}");
        let foreign = fixture.call(caller, (Method::GET, &uri), None).await;
        assert_eq!(shown(&foreign), shown(&malformed), "{foreign:?}");
    }
    fixture.finish().await;
}
