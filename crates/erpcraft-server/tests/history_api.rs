// SPDX-License-Identifier: AGPL-3.0-only
//! A record's history route against a real Postgres: the audit rows of a created and changed
//! record, newest first, by name and by id; paging with a cursor; a record the user may not read,
//! answered exactly as a missing one; a link value the reader's user permissions refuse, hidden in
//! its row; a row whose values were left out for size, shown with its `omitted` marker; and the
//! single Tenant Settings record's history, keyed by the tenant. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{Method, StatusCode};
use erpcraft_audit::{Actor, Entry, record};
use erpcraft_auth::TenantId;
use erpcraft_core::audit::{Event, MAX_CHANGES_BYTES, Record};
use serde_json::{Value, json};

use common::{COMPANY, Fixture, OTHER_COMPANY, TENANT, US, User};

const COMPANIES: &str = "/api/v1/companies";

const SETTINGS: &str = "/api/v1/tenant-settings";
const SETTINGS_HISTORY: &str = "/api/v1/tenant-settings/history";

/// The writable fields of Tenant Settings.
const SETTINGS_FIELDS: [&str; 7] = [
    "country",
    "locale",
    "time_zone",
    "default_currency",
    "date_format",
    "time_format",
    "first_day_of_the_week",
];

fn company(name: &str, abbr: &str) -> Value {
    json!({ "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD" })
}

async fn manager(fixture: &Fixture) -> User {
    fixture.user("manager@example.com", &["System Manager"]).await
}

/// Creates the company `name` and changes its tax id once per value in `tax_ids`, as `user`.
async fn create_and_change(fixture: &Fixture, user: &User, (name, tax_ids): (&str, &[&str])) {
    let body = company(name, "HL");
    let created = fixture.write(user, (Method::POST, COMPANIES), (Some(&body), "create")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let path = format!("{COMPANIES}/{}", name.replace(' ', "%20"));
    for (step, tax_id) in tax_ids.iter().enumerate() {
        let patch = json!({ "tax_id": tax_id });
        let key = format!("change-{step}");
        let changed = fixture.write(user, (Method::PATCH, &path), (Some(&patch), &key)).await;
        assert_eq!(changed.status, StatusCode::OK, "{changed:?}");
    }
}

fn entries(reply: &common::Reply) -> &Vec<Value> {
    reply.body["data"].as_array().expect("a history's data is an array")
}

fn operations(reply: &common::Reply) -> Vec<&str> {
    entries(reply).iter().map(|entry| entry["operation"].as_str().unwrap()).collect()
}

fn ids(reply: &common::Reply) -> Vec<i64> {
    entries(reply).iter().map(|entry| entry["id"].as_i64().unwrap()).collect()
}

#[tokio::test]
async fn a_created_then_changed_record_has_its_rows_newest_first() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    create_and_change(&fixture, &user, ("Hist Ltd", &["T-1"])).await;
    let path = "/api/v1/companies/Hist%20Ltd/history";
    let by_name = fixture.call(&user, (Method::GET, path), None).await;
    assert_eq!(by_name.status, StatusCode::OK, "{by_name:?}");
    by_name.assert_request_id_matches();
    assert_eq!(operations(&by_name), ["change", "create"]);
    let listed = ids(&by_name);
    let [newest, oldest] = listed.as_slice() else { panic!("two rows: {by_name:?}") };
    assert!(newest > oldest, "{by_name:?}");
    assert_eq!(by_name.body["meta"]["has_more"], json!(false));
    assert_eq!(by_name.body["meta"]["cursor"], Value::Null);

    let change = &entries(&by_name)[0];
    assert_eq!(change["record_name"], json!("Hist Ltd"));
    let user_id = user.principal.user_id.0;
    assert_eq!(change["actor"], json!({ "kind": "user", "user_id": user_id }));
    let at = change["at"].as_str().unwrap();
    assert!(at.len() == 20 && at.ends_with('Z') && at.as_bytes()[10] == b'T', "{at}");
    let changed: Vec<&str> = change["changes"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["field"].as_str().unwrap())
        .collect();
    assert!(changed.contains(&"tax_id"), "{change}");

    let id = fixture.company_id("Hist Ltd").await.unwrap();
    let uri = format!("/api/v1/companies/by-id/{id}/history");
    let by_id = fixture.call(&user, (Method::GET, &uri), None).await;
    assert_eq!(by_id.status, StatusCode::OK, "{by_id:?}");
    assert_eq!(by_id.body["data"], by_name.body["data"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_history_pages_by_cursor_and_says_exactly_when_more_follow() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    // Four rows: the create and three changes.
    create_and_change(&fixture, &user, ("Paged Ltd", &["T-1", "T-2", "T-3"])).await;
    let path = "/api/v1/companies/Paged%20Ltd/history";
    let first = fixture.call(&user, (Method::GET, &format!("{path}?limit=2")), None).await;
    assert_eq!(first.status, StatusCode::OK, "{first:?}");
    assert_eq!(operations(&first), ["change", "change"]);
    assert_eq!(first.body["meta"]["has_more"], json!(true));
    let cursor = first.body["meta"]["cursor"].as_str().unwrap();

    // The second page is full too, but nothing is older: no cursor.
    let uri = format!("{path}?limit=2&cursor={cursor}");
    let second = fixture.call(&user, (Method::GET, &uri), None).await;
    assert_eq!(second.status, StatusCode::OK, "{second:?}");
    assert_eq!(operations(&second), ["change", "create"]);
    assert_eq!(second.body["meta"]["has_more"], json!(false));
    assert_eq!(second.body["meta"]["cursor"], Value::Null);

    let mut all: Vec<i64> = ids(&first).into_iter().chain(ids(&second)).collect();
    let listed = all.clone();
    all.sort_unstable_by(|a, b| b.cmp(a));
    all.dedup();
    assert_eq!(all, listed, "four distinct rows, newest first");

    let everything = fixture.call(&user, (Method::GET, path), None).await;
    assert_eq!(ids(&everything), listed);
    fixture.finish().await;
}

#[tokio::test]
async fn a_bad_cursor_or_limit_is_a_bad_request() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    for query in ["cursor=abc", "cursor=0", "cursor=-4", "limit=0", "limit=101"] {
        let uri = format!("/api/v1/companies/Test%20Co/history?{query}");
        let reply = fixture.call(&user, (Method::GET, &uri), None).await;
        let bad = (StatusCode::BAD_REQUEST, Some("BAD_REQUEST"));
        assert_eq!((reply.status, reply.code()), bad, "{query}: {reply:?}");
    }
    fixture.finish().await;
}

/// What a client is shown of a reply: status, error code and message.
fn shown(reply: &common::Reply) -> (StatusCode, Value, Value) {
    (reply.status, reply.body["error"]["code"].clone(), reply.body["error"]["message"].clone())
}

/// Checks the history at `path` reads, for `user`, exactly as the history of a record that does
/// not exist.
async fn assert_history_reads_as_missing(fixture: &Fixture, user: &User, path: &str) {
    let hidden = fixture.call(user, (Method::GET, path), None).await;
    let no_name = "/api/v1/companies/No%20Such%20Co/history";
    let missing = fixture.call(user, (Method::GET, no_name), None).await;
    assert_eq!((missing.status, missing.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
    let no_id = "/api/v1/companies/by-id/999999/history";
    let missing_by_id = fixture.call(user, (Method::GET, no_id), None).await;
    assert_eq!(shown(&missing_by_id), shown(&missing));
    assert_eq!(shown(&hidden), shown(&missing), "{hidden:?}");
    hidden.assert_request_id_matches();
}

#[tokio::test]
async fn a_user_who_may_not_read_the_record_is_told_it_is_missing() {
    let fixture = Fixture::new().await;
    let nobody = fixture.user("nobody@example.com", &[]).await;
    assert_history_reads_as_missing(&fixture, &nobody, "/api/v1/companies/Test%20Co/history").await;
    let by_id = format!("/api/v1/companies/by-id/{COMPANY}/history");
    assert_history_reads_as_missing(&fixture, &nobody, &by_id).await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_held_to_one_company_reads_only_its_history() {
    let fixture = Fixture::new().await;
    let user = fixture.user("held@example.com", &["Accounts Manager"]).await;
    fixture.restrict_to_company(&user, COMPANY).await;
    let own = format!("/api/v1/companies/by-id/{COMPANY}/history");
    let own = fixture.call(&user, (Method::GET, &own), None).await;
    assert_eq!(own.status, StatusCode::OK, "{own:?}");
    let other = format!("/api/v1/companies/by-id/{OTHER_COMPANY}/history");
    assert_history_reads_as_missing(&fixture, &user, &other).await;
    assert_history_reads_as_missing(&fixture, &user, "/api/v1/companies/Other%20Co/history").await;
    fixture.finish().await;
}

/// Moves Test Co's parent from Other Co to Third Co (which `user` creates first), changing its tax
/// id each time; Third Co's id.
async fn move_parent(fixture: &Fixture, user: &User) -> i64 {
    let body = company("Third Co", "THC");
    let created = fixture.write(user, (Method::POST, COMPANIES), (Some(&body), "third")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let path = format!("{COMPANIES}/by-id/{COMPANY}");
    for (parent, tax_id, key) in [("Other Co", "T-1", "move-1"), ("Third Co", "T-2", "move-2")] {
        let patch = json!({ "parent_company": parent, "tax_id": tax_id });
        let moved = fixture.write(user, (Method::PATCH, &path), (Some(&patch), key)).await;
        assert_eq!(moved.status, StatusCode::OK, "{moved:?}");
    }
    fixture.company_id("Third Co").await.unwrap()
}

/// The `parent_company` change and the `hidden` list of each row of a history reply.
fn parents_and_hidden(reply: &common::Reply) -> Vec<(Value, Value)> {
    entries(reply)
        .iter()
        .map(|entry| {
            let fields = entry["changes"]["fields"].as_array().unwrap();
            let parent = fields.iter().find(|field| field["field"] == "parent_company").unwrap();
            (json!([parent["old"], parent["new"]]), entry["hidden"].clone())
        })
        .collect()
}

/// The tax ids of each row of a history reply, old and new.
fn tax_ids(reply: &common::Reply) -> Vec<Value> {
    entries(reply)
        .iter()
        .map(|entry| {
            let fields = entry["changes"]["fields"].as_array().unwrap();
            let tax_id = fields.iter().find(|field| field["field"] == "tax_id").unwrap();
            json!([tax_id["old"], tax_id["new"]])
        })
        .collect()
}

#[tokio::test]
async fn a_link_value_the_reader_may_not_see_is_hidden_and_its_row_kept() {
    let fixture = Fixture::new().await;
    let manager = manager(&fixture).await;
    let third = move_parent(&fixture, &manager).await;
    let held = fixture.user("held@example.com", &["Accounts User"]).await;
    fixture.restrict_to_company(&held, COMPANY).await;
    fixture.restrict_to_company(&held, third).await;
    let path = format!("{COMPANIES}/by-id/{COMPANY}/history");

    let for_held = fixture.call(&held, (Method::GET, &path), None).await;
    assert_eq!(for_held.status, StatusCode::OK, "{for_held:?}");
    // Newest first: Other Co to Third Co, then nothing to Other Co, which `held` may not reach.
    let hidden = json!(["parent_company"]);
    assert_eq!(
        parents_and_hidden(&for_held),
        [(json!([null, "Third Co"]), hidden.clone()), (json!([null, null]), hidden)]
    );
    let for_manager = fixture.call(&manager, (Method::GET, &path), None).await;
    assert_eq!(for_manager.status, StatusCode::OK, "{for_manager:?}");
    let nothing = json!([]);
    assert_eq!(
        parents_and_hidden(&for_manager),
        [(json!(["Other Co", "Third Co"]), nothing.clone()), (json!([null, "Other Co"]), nothing)]
    );
    // The same rows and cursor for both, and a field that is not a link is never hidden.
    assert_eq!(ids(&for_held), ids(&for_manager));
    for key in ["cursor", "has_more"] {
        assert_eq!(for_held.body["meta"][key], for_manager.body["meta"][key], "{key}");
    }
    let both_tax_ids = [json!(["T-1", "T-2"]), json!([null, "T-1"])];
    assert_eq!(tax_ids(&for_held), both_tax_ids);
    assert_eq!(tax_ids(&for_manager), both_tax_ids);
    fixture.finish().await;
}

/// Writes, as `user`, an audit row of a change to Test Co whose tax id is far past the size
/// limit, straight through the writer (no request could send such a value).
async fn write_huge_change(fixture: &Fixture, user: &User) {
    let huge = "x".repeat(MAX_CHANGES_BYTES.saturating_mul(2));
    let old = json!({"abbr": "TC", "tax_id": null}).as_object().cloned().unwrap();
    let new = json!({"abbr": "TCO", "tax_id": huge}).as_object().cloned().unwrap();
    let entry = Entry {
        tenant: TenantId(TENANT),
        actor: Actor::User(user.principal.user_id),
        agent: None,
        record_type: "company",
        record_id: COMPANY,
        event: Event::Change {
            old: Record { name: "Test Co", values: &old },
            new: Record { name: "Test Co", values: &new },
        },
    };
    let mut tx = common::db::begin_for(&fixture.pool, TENANT).await;
    let schema = erpcraft_core::platform_schema().unwrap();
    record(&mut tx, &schema, &entry).await.unwrap().unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_row_whose_values_were_left_out_for_size_shows_its_marker() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    write_huge_change(&fixture, &user).await;
    let path = format!("{COMPANIES}/by-id/{COMPANY}/history");
    let history = fixture.call(&user, (Method::GET, &path), None).await;
    assert_eq!(history.status, StatusCode::OK, "{history:?}");
    let [entry] = entries(&history).as_slice() else { panic!("one row: {history:?}") };
    let fields = json!([
        {"kind": "value", "field": "abbr", "old": "TC", "new": "TCO"},
        {"kind": "omitted", "field": "tax_id"},
    ]);
    assert_eq!(entry["changes"]["fields"], fields);
    assert_eq!(entry["hidden"], json!([]));
    fixture.finish().await;
}

/// Replaces the Tenant Settings with the values they have but `time_zone`, as `user`, under
/// idempotency key `key`.
async fn replace_time_zone(fixture: &Fixture, user: &User, (time_zone, key): (&str, &str)) {
    let read = fixture.call(user, (Method::GET, SETTINGS), None).await;
    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    let mut body = json!({});
    for field in SETTINGS_FIELDS {
        body[field] = read.body["data"][field].clone();
    }
    body["time_zone"] = json!(time_zone);
    let replaced = fixture.write(user, (Method::PUT, SETTINGS), (Some(&body), key)).await;
    assert_eq!(replaced.status, StatusCode::OK, "{replaced:?}");
}

#[tokio::test]
async fn the_tenant_settings_history_shows_a_replace() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    replace_time_zone(&fixture, &user, ("Europe/Madrid", "settings-1")).await;
    let history = fixture.call(&user, (Method::GET, SETTINGS_HISTORY), None).await;
    assert_eq!(history.status, StatusCode::OK, "{history:?}");
    history.assert_request_id_matches();
    assert_eq!(operations(&history), ["change"]);
    let change = &entries(&history)[0];
    let user_id = user.principal.user_id.0;
    assert_eq!(change["actor"], json!({ "kind": "user", "user_id": user_id }));
    let changed: Vec<&str> = change["changes"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["field"].as_str().unwrap())
        .collect();
    assert_eq!(changed, ["time_zone"], "{change}");
    assert_eq!(history.body["meta"]["has_more"], json!(false));
    assert_eq!(history.body["meta"]["cursor"], Value::Null);
    fixture.finish().await;
}

#[tokio::test]
async fn the_tenant_settings_history_pages_by_cursor() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    replace_time_zone(&fixture, &user, ("Europe/Madrid", "settings-1")).await;
    replace_time_zone(&fixture, &user, ("Europe/Berlin", "settings-2")).await;
    let uri = format!("{SETTINGS_HISTORY}?limit=1");
    let first = fixture.call(&user, (Method::GET, &uri), None).await;
    assert_eq!(first.status, StatusCode::OK, "{first:?}");
    assert_eq!(first.body["meta"]["has_more"], json!(true));
    let cursor = first.body["meta"]["cursor"].as_str().unwrap();
    let uri = format!("{SETTINGS_HISTORY}?limit=1&cursor={cursor}");
    let second = fixture.call(&user, (Method::GET, &uri), None).await;
    assert_eq!(second.status, StatusCode::OK, "{second:?}");
    assert_eq!(second.body["meta"]["has_more"], json!(false));
    let (first_ids, second_ids) = (ids(&first), ids(&second));
    let [newest] = first_ids.as_slice() else { panic!("one row: {first:?}") };
    let [oldest] = second_ids.as_slice() else { panic!("one row: {second:?}") };
    assert!(newest > oldest, "{first:?} {second:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_who_may_not_read_the_tenant_settings_is_told_their_history_is_missing() {
    let fixture = Fixture::new().await;
    let plain = fixture.user("plain@example.com", &[]).await;
    // The All role's rule lets every user read the settings, and so their history.
    let allowed = fixture.call(&plain, (Method::GET, SETTINGS_HISTORY), None).await;
    assert_eq!(allowed.status, StatusCode::OK, "{allowed:?}");
    // Without that rule the user may not read the record, nor its history.
    sqlx::query(
        "DELETE FROM permission_rule AS p USING \"role\" AS r \
          WHERE p.tenant_id = $1 AND p.record_type = 'tenant_settings' \
            AND r.tenant_id = p.tenant_id AND r.id = p.\"role\" AND r.role_name = 'All'",
    )
    .bind(TENANT)
    .execute(&fixture.db.pool)
    .await
    .expect("remove the All role's rule on Tenant Settings");
    let read = fixture.call(&plain, (Method::GET, SETTINGS), None).await;
    assert_eq!(read.status, StatusCode::NOT_FOUND, "{read:?}");
    assert_history_reads_as_missing(&fixture, &plain, SETTINGS_HISTORY).await;
    fixture.finish().await;
}
