// SPDX-License-Identifier: AGPL-3.0-only
//! A record's version on the wire (#72), against a real Postgres: reads, creates, replaces and
//! updates carry it in `ETag` (lists do not); `PUT`, `PATCH` and `DELETE` with a matching
//! `If-Match` go through and answer the new version, with a stale one they are refused with
//! `412 PRECONDITION_FAILED` and change nothing, by name, by id and on the single record; an
//! `If-Match` that is not one strong tag is a bad request; a record the caller may not read is
//! still answered as missing whatever `If-Match` says, and so is a stale version to a caller who
//! may write or delete a record but not read it; a replayed write answers the `ETag` of its
//! first answer; and a body read with its links' ids (`_links`, #77) and sent back with its
//! `If-Match` after the linked record was renamed and its old name taken by another links to the
//! record it was read with (the rename left the version as it was). Built only with
//! `--features postgres-tests`.
//!
//! The expected tags are built from the record's id and the database's `modified_at`
//! (microseconds since the epoch: the version `erpcraft-records` defines; clients treat it as
//! opaque), or compared between answers; none is computed by the server's code.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{HeaderValue, Method, StatusCode, header};
use erpcraft_api::IF_MATCH_HEADER;
use erpcraft_server::REPLAYED_HEADER;
use serde_json::{Value, json};

use common::{COMPANY, Fixture, OTHER_COMPANY, TENANT, User, request};

const COMPANIES: &str = "/api/v1/companies";
const TEST_CO: &str = "/api/v1/companies/Test%20Co";
const SETTINGS: &str = "/api/v1/tenant-settings";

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

/// A version no record has: far in the past.
const STALE: &str = "\"1\"";

async fn manager(fixture: &Fixture) -> User {
    fixture.user("manager@example.com", &["System Manager"]).await
}

/// The strong tag of company `id`'s version, `<id>.<micros>` from its stored `modified_at`, read
/// as the superuser.
async fn company_tag(fixture: &Fixture, id: i64) -> String {
    let micros: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM modified_at) * 1000000)::bigint FROM company \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(TENANT)
    .bind(id)
    .fetch_one(&fixture.db.pool)
    .await
    .unwrap();
    format!("\"{id}.{micros}\"")
}

/// The tenant's stored time zone, read as the superuser.
async fn stored_time_zone(fixture: &Fixture) -> String {
    sqlx::query_scalar("SELECT time_zone FROM tenant_settings WHERE tenant_id = $1")
        .bind(TENANT)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap()
}

/// Test Co's stored tax id, read as the superuser.
async fn test_co_tax_id(fixture: &Fixture) -> Option<String> {
    sqlx::query_scalar("SELECT tax_id FROM company WHERE tenant_id = $1 AND id = $2")
        .bind(TENANT)
        .bind(COMPANY)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap()
}

/// A write as `user` with idempotency key `key` and `If-Match: if_match`.
async fn write_if(
    fixture: &Fixture,
    user: &User,
    (method, uri): (Method, &str),
    (body, key, if_match): (Option<&Value>, &str, &str),
) -> common::Reply {
    let mut request = request(Some(user), (method, uri), (body, Some(key)));
    let value = HeaderValue::from_str(if_match).unwrap();
    request.headers_mut().insert(IF_MATCH_HEADER, value);
    fixture.send(request).await
}

fn etag(reply: &common::Reply) -> Option<&str> {
    reply.header(header::ETAG.as_str())
}

#[tokio::test]
async fn reads_and_writes_of_one_record_carry_its_version_and_lists_do_not() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let stored = company_tag(&fixture, COMPANY).await;
    let by_name = fixture.call(&user, (Method::GET, TEST_CO), None).await;
    let by_id_path = format!("{COMPANIES}/by-id/{COMPANY}");
    let by_id = fixture.call(&user, (Method::GET, &by_id_path), None).await;
    assert_eq!(etag(&by_name), Some(stored.as_str()), "{by_name:?}");
    assert_eq!(etag(&by_id), Some(stored.as_str()), "{by_id:?}");
    let listed = fixture.call(&user, (Method::GET, COMPANIES), None).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(etag(&listed), None);
    let single = fixture.call(&user, (Method::GET, SETTINGS), None).await;
    assert!(etag(&single).is_some_and(|tag| tag.starts_with('"')), "{single:?}");
    let body = json!({
        "company_name": "Tagged Ltd", "abbr": "TL", "country": common::US,
        "default_currency": "USD"
    });
    let created = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "make")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let id = fixture.company_id("Tagged Ltd").await.unwrap();
    assert_eq!(etag(&created), Some(company_tag(&fixture, id).await.as_str()));
    fixture.finish().await;
}

#[tokio::test]
async fn a_matching_if_match_writes_and_answers_the_new_version() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let read = fixture.call(&user, (Method::GET, TEST_CO), None).await;
    let first = etag(&read).unwrap().to_owned();
    let patch = json!({ "tax_id": "X-1" });
    let updated =
        write_if(&fixture, &user, (Method::PATCH, TEST_CO), (Some(&patch), "p1", &first)).await;
    assert_eq!(updated.status, StatusCode::OK, "{updated:?}");
    let second = etag(&updated).unwrap().to_owned();
    assert_ne!(second, first);
    assert_eq!(second, company_tag(&fixture, COMPANY).await);
    // By id, with the version the update answered.
    let by_id = format!("{COMPANIES}/by-id/{COMPANY}");
    let mut whole = read.body["data"].clone();
    whole["tax_id"] = json!("X-2");
    let replaced =
        write_if(&fixture, &user, (Method::PUT, &by_id), (Some(&whole), "r1", &second)).await;
    assert_eq!(replaced.status, StatusCode::OK, "{replaced:?}");
    assert_ne!(etag(&replaced), Some(second.as_str()));
    assert_eq!(test_co_tax_id(&fixture).await.as_deref(), Some("X-2"));
    fixture.finish().await;
}

#[tokio::test]
async fn a_stale_if_match_is_412_and_changes_nothing_by_name_by_id_and_single() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let before = company_tag(&fixture, COMPANY).await;
    let patch = json!({ "tax_id": "X-1" });
    let by_id = format!("{COMPANIES}/by-id/{COMPANY}");
    for (path, key) in [(TEST_CO, "stale-name"), (by_id.as_str(), "stale-id")] {
        let refused =
            write_if(&fixture, &user, (Method::PATCH, path), (Some(&patch), key, STALE)).await;
        let stale = (StatusCode::PRECONDITION_FAILED, Some("PRECONDITION_FAILED"));
        assert_eq!((refused.status, refused.code()), stale, "{path}: {refused:?}");
        refused.assert_request_id_matches();
    }
    assert_eq!(test_co_tax_id(&fixture).await, None);
    assert_eq!(company_tag(&fixture, COMPANY).await, before);
    let read = fixture.call(&user, (Method::GET, SETTINGS), None).await;
    let mut settings = json!({});
    for field in SETTINGS_FIELDS {
        settings[field] = read.body["data"][field].clone();
    }
    settings["time_zone"] = json!("Europe/Madrid");
    let refused =
        write_if(&fixture, &user, (Method::PUT, SETTINGS), (Some(&settings), "s1", STALE)).await;
    assert_eq!(refused.status, StatusCode::PRECONDITION_FAILED, "{refused:?}");
    assert_eq!(stored_time_zone(&fixture).await, "Etc/UTC");
    let current = etag(&read).unwrap();
    let saved =
        write_if(&fixture, &user, (Method::PUT, SETTINGS), (Some(&settings), "s2", current)).await;
    assert_eq!(saved.status, StatusCode::OK, "{saved:?}");
    assert_eq!(stored_time_zone(&fixture).await, "Europe/Madrid");
    fixture.finish().await;
}

#[tokio::test]
async fn a_delete_goes_through_only_with_the_current_version() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let body = json!({
        "company_name": "Brief Ltd", "abbr": "BL", "country": common::US,
        "default_currency": "USD"
    });
    let created = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "make")).await;
    let current = etag(&created).unwrap().to_owned();
    let path = (Method::DELETE, "/api/v1/companies/Brief%20Ltd");
    let refused = write_if(&fixture, &user, path.clone(), (None, "drop-1", STALE)).await;
    assert_eq!(refused.status, StatusCode::PRECONDITION_FAILED, "{refused:?}");
    assert!(fixture.company_id("Brief Ltd").await.is_some(), "the record is still there");
    let deleted = write_if(&fixture, &user, path, (None, "drop-2", &current)).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    assert_eq!(fixture.company_id("Brief Ltd").await, None);
    fixture.finish().await;
}

#[tokio::test]
async fn an_if_match_that_is_not_one_strong_tag_is_a_bad_request() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let patch = json!({ "tax_id": "X-1" });
    let current = company_tag(&fixture, COMPANY).await;
    let weak = format!("W/{current}");
    let list = format!("{current}, {current}");
    for (step, value) in ["*", weak.as_str(), list.as_str(), "7"].into_iter().enumerate() {
        let key = format!("bad-{step}");
        let refused =
            write_if(&fixture, &user, (Method::PATCH, TEST_CO), (Some(&patch), &key, value)).await;
        let bad = (StatusCode::BAD_REQUEST, Some("BAD_REQUEST"));
        assert_eq!((refused.status, refused.code()), bad, "{value}: {refused:?}");
    }
    assert_eq!(test_co_tax_id(&fixture).await, None);
    fixture.finish().await;
}

#[tokio::test]
async fn a_hidden_record_with_if_match_still_reads_as_missing() {
    let fixture = Fixture::new().await;
    let user = fixture.user("held@example.com", &["Accounts Manager"]).await;
    fixture.restrict_to_company(&user, COMPANY).await;
    let current = company_tag(&fixture, OTHER_COMPANY).await;
    let path = format!("{COMPANIES}/by-id/{OTHER_COMPANY}");
    let patch = json!({ "tax_id": "X-1" });
    for (step, tag) in [STALE, current.as_str()].into_iter().enumerate() {
        let key = format!("hidden-{step}");
        let refused =
            write_if(&fixture, &user, (Method::PATCH, &path), (Some(&patch), &key, tag)).await;
        let missing = (StatusCode::NOT_FOUND, Some("NOT_FOUND"));
        assert_eq!((refused.status, refused.code()), missing, "{tag}: {refused:?}");
        let key = format!("hidden-drop-{step}");
        let dropped = write_if(&fixture, &user, (Method::DELETE, &path), (None, &key, tag)).await;
        assert_eq!((dropped.status, dropped.code()), missing, "{tag}: {dropped:?}");
    }
    fixture.finish().await;
}

/// Makes role `role_name` whose rights on companies are Create and Delete without Read (the
/// database refuses a rule with Write and no Read, so Delete is the one write such a caller has),
/// through the owner's connection (the application role may not write roles or rules).
async fn blind_deleter_role(fixture: &Fixture, role_name: &str) {
    sqlx::query("INSERT INTO \"role\" (tenant_id, name, role_name) VALUES ($1, $2, $2)")
        .bind(TENANT)
        .bind(role_name)
        .execute(&fixture.db.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO permission_rule \
           (tenant_id, name, \"role\", record_type, \"read\", \"create\", \"delete\") \
         SELECT $1, 'blind-company-writer', id, 'company', false, true, true \
           FROM \"role\" WHERE tenant_id = $1 AND role_name = $2",
    )
    .bind(TENANT)
    .bind(role_name)
    .execute(&fixture.db.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_stale_version_is_missing_to_a_caller_who_may_delete_but_not_read() {
    let fixture = Fixture::new().await;
    blind_deleter_role(&fixture, "Blind Deleter").await;
    let user = fixture.user("blind@example.com", &["Blind Deleter"]).await;
    let missing = (StatusCode::NOT_FOUND, Some("NOT_FOUND"));
    let by_id = format!("{COMPANIES}/by-id/{COMPANY}");
    for (step, path) in [TEST_CO, by_id.as_str(), "/api/v1/companies/No%20Such"].iter().enumerate()
    {
        let key = format!("blind-drop-{step}");
        let dropped = write_if(&fixture, &user, (Method::DELETE, path), (None, &key, STALE)).await;
        assert_eq!((dropped.status, dropped.code()), missing, "{path}: {dropped:?}");
    }
    assert_eq!(fixture.company_id("Test Co").await, Some(COMPANY));
    fixture.finish().await;
}

#[tokio::test]
async fn a_replayed_write_answers_the_etag_of_its_first_answer() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let read = fixture.call(&user, (Method::GET, TEST_CO), None).await;
    let first = etag(&read).unwrap().to_owned();
    let patch = json!({ "tax_id": "X-1" });
    let path = (Method::PATCH, TEST_CO);
    let once = write_if(&fixture, &user, path.clone(), (Some(&patch), "again", &first)).await;
    // The same request again: the record's version has moved past `first`, but the replay is
    // answered from the stored response, not checked again.
    let replay = write_if(&fixture, &user, path, (Some(&patch), "again", &first)).await;
    assert_eq!((once.status, replay.status), (StatusCode::OK, StatusCode::OK), "{replay:?}");
    assert_eq!(replay.header(REPLAYED_HEADER), Some("true"));
    assert!(etag(&once).is_some());
    assert_eq!(etag(&replay), etag(&once));
    let body = json!({
        "company_name": "Again Ltd", "abbr": "AL", "country": common::US,
        "default_currency": "USD"
    });
    let made = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "make")).await;
    let remade = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "make")).await;
    assert_eq!(remade.header(REPLAYED_HEADER), Some("true"));
    assert!(etag(&made).is_some());
    assert_eq!(etag(&remade), etag(&made));
    fixture.finish().await;
}

/// Test Co's stored parent company, read as the superuser.
async fn test_co_parent(fixture: &Fixture) -> Option<i64> {
    sqlx::query_scalar("SELECT parent_company FROM company WHERE tenant_id = $1 AND id = $2")
        .bind(TENANT)
        .bind(COMPANY)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_body_sent_back_after_a_linked_rename_links_to_the_record_it_was_read_with() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let parent = json!({ "parent_company": "Other Co" });
    let linked = fixture.write(&user, (Method::PATCH, TEST_CO), (Some(&parent), "p1")).await;
    assert_eq!(linked.status, StatusCode::OK, "{linked:?}");
    let saved = fixture.call(&user, (Method::GET, TEST_CO), None).await;
    let entry = json!({ "id": OTHER_COMPANY, "name": "Other Co" });
    assert_eq!(saved.body["data"]["_links"]["parent_company"], entry);
    // Other Co is renamed, and a new company takes its old name; Test Co's version stays.
    let other = format!("{COMPANIES}/by-id/{OTHER_COMPANY}");
    let rename = json!({ "company_name": "Old Other Co" });
    let renamed = fixture.write(&user, (Method::PATCH, &other), (Some(&rename), "r1")).await;
    assert_eq!(renamed.status, StatusCode::OK, "{renamed:?}");
    let body = json!({
        "company_name": "Other Co", "abbr": "OC2", "country": common::US,
        "default_currency": "USD"
    });
    let made = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "c1")).await;
    assert_eq!(made.status, StatusCode::CREATED, "{made:?}");
    let version = etag(&saved).unwrap();
    let sent = Some(&saved.body["data"]);
    let put = write_if(&fixture, &user, (Method::PUT, TEST_CO), (sent, "w1", version)).await;
    assert_eq!(put.status, StatusCode::OK, "{put:?}");
    assert_eq!(test_co_parent(&fixture).await, Some(OTHER_COMPANY));
    assert_eq!(put.body["data"]["parent_company"], json!("Old Other Co"));
    fixture.finish().await;
}
