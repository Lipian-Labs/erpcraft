// SPDX-License-Identifier: AGPL-3.0-only
//! Every record operation end to end, against a real Postgres, on platform record types:
//! Company (list, create, read, replace, update, delete, by name and by id), Currency, and the
//! single Tenant Settings (read and replace); and a refused request for each kind of rule the
//! platform's default rules have: a read or write of a record the user may not read answers as
//! for a missing record, a refused write of one they may read and a refused list or create stay
//! 403, and a link to a record the user permissions refuse answers exactly as a link to no record
//! (422). Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};

use common::{COMPANY, Fixture, TENANT, US, User};

const COMPANIES: &str = "/api/v1/companies";
const SYSTEM_MANAGER: &str = "System Manager";

fn company(name: &str, abbr: &str) -> Value {
    json!({ "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD" })
}

async fn manager(fixture: &Fixture) -> User {
    fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await
}

fn names(reply: &common::Reply) -> Vec<String> {
    reply.body["data"]
        .as_array()
        .expect("a list's data is an array")
        .iter()
        .map(|record| record["company_name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn list_pages_through_the_companies_with_a_cursor() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let all = fixture.call(&user, (Method::GET, COMPANIES), None).await;
    assert_eq!(all.status, StatusCode::OK, "{all:?}");
    assert_eq!(names(&all), ["Test Co", "Other Co"]);
    assert_eq!(all.body["meta"]["has_more"], json!(false));
    all.assert_request_id_matches();

    let first = fixture.call(&user, (Method::GET, "/api/v1/companies?limit=1"), None).await;
    assert_eq!(names(&first), ["Test Co"]);
    assert_eq!(first.body["meta"]["has_more"], json!(true));
    let cursor = first.body["meta"]["cursor"].as_str().unwrap();
    let uri = format!("/api/v1/companies?limit=1&cursor={cursor}");
    let second = fixture.call(&user, (Method::GET, &uri), None).await;
    assert_eq!(names(&second), ["Other Co"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_limit_outside_1_to_100_is_a_bad_request() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    for query in ["limit=0", "limit=101", "limit=x"] {
        let uri = format!("{COMPANIES}?{query}");
        let uri = uri.as_str();
        let reply = fixture.call(&user, (Method::GET, uri), None).await;
        assert_eq!((reply.status, reply.code()), (StatusCode::BAD_REQUEST, Some("BAD_REQUEST")));
    }
    fixture.finish().await;
}

#[tokio::test]
async fn create_answers_201_with_the_location_by_name() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let body = company("Acme Ltd", "AL");
    let created = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "create-1")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    assert_eq!(created.header(header::LOCATION.as_str()), Some("/api/v1/companies/Acme%20Ltd"));
    assert_eq!(created.body["data"]["abbr"], json!("AL"));
    let read = fixture.call(&user, (Method::GET, "/api/v1/companies/Acme%20Ltd"), None).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.body["data"]["company_name"], json!("Acme Ltd"));
    fixture.finish().await;
}

#[tokio::test]
async fn read_by_name_and_by_id_give_the_same_record() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let by_name = fixture.call(&user, (Method::GET, "/api/v1/companies/Test%20Co"), None).await;
    let uri = format!("/api/v1/companies/by-id/{COMPANY}");
    let by_id = fixture.call(&user, (Method::GET, &uri), None).await;
    assert_eq!(by_name.status, StatusCode::OK, "{by_name:?}");
    assert_eq!(by_id.status, StatusCode::OK, "{by_id:?}");
    assert_eq!(by_name.body["data"], by_id.body["data"]);
    assert_eq!(by_name.body["data"]["abbr"], json!("TC"));
    fixture.finish().await;
}

#[tokio::test]
async fn an_unknown_name_is_not_found_and_a_bad_id_is_a_bad_request() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let missing = fixture.call(&user, (Method::GET, "/api/v1/companies/Nobody"), None).await;
    assert_eq!((missing.status, missing.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
    let bad = fixture.call(&user, (Method::GET, "/api/v1/companies/by-id/seven"), None).await;
    assert_eq!((bad.status, bad.code()), (StatusCode::BAD_REQUEST, Some("BAD_REQUEST")));
    fixture.finish().await;
}

#[tokio::test]
async fn replace_by_name_and_by_id_store_the_whole_body() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let mut body = company("Test Co", "TC");
    body["tax_id"] = json!("TAX-1");
    let path = "/api/v1/companies/Test%20Co";
    let by_name = fixture.write(&user, (Method::PUT, path), (Some(&body), "put-1")).await;
    assert_eq!(by_name.status, StatusCode::OK, "{by_name:?}");
    assert_eq!(by_name.body["data"]["tax_id"], json!("TAX-1"));

    body["tax_id"] = json!("TAX-2");
    let uri = format!("/api/v1/companies/by-id/{COMPANY}");
    let by_id = fixture.write(&user, (Method::PUT, &uri), (Some(&body), "put-2")).await;
    assert_eq!(by_id.status, StatusCode::OK, "{by_id:?}");
    let read = fixture.call(&user, (Method::GET, path), None).await;
    assert_eq!(read.body["data"]["tax_id"], json!("TAX-2"));
    fixture.finish().await;
}

#[tokio::test]
async fn update_by_name_and_by_id_change_only_the_fields_sent() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let path = "/api/v1/companies/Test%20Co";
    let patch = json!({ "tax_id": "TAX-9" });
    let by_name = fixture.write(&user, (Method::PATCH, path), (Some(&patch), "patch-1")).await;
    assert_eq!(by_name.status, StatusCode::OK, "{by_name:?}");
    assert_eq!(by_name.body["data"]["tax_id"], json!("TAX-9"));
    assert_eq!(by_name.body["data"]["abbr"], json!("TC"));

    let uri = format!("/api/v1/companies/by-id/{COMPANY}");
    let patch = json!({ "abbr": "TCO" });
    let by_id = fixture.write(&user, (Method::PATCH, &uri), (Some(&patch), "patch-2")).await;
    assert_eq!(by_id.status, StatusCode::OK, "{by_id:?}");
    assert_eq!(by_id.body["data"]["abbr"], json!("TCO"));
    assert_eq!(by_id.body["data"]["tax_id"], json!("TAX-9"));
    fixture.finish().await;
}

#[tokio::test]
async fn delete_by_name_and_by_id_answer_204_and_the_record_is_gone() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    for (name, abbr) in [("Gone One", "G1"), ("Gone Two", "G2")] {
        let body = company(name, abbr);
        let created = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), abbr)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    }
    let by_name = "/api/v1/companies/Gone%20One";
    let deleted = fixture.write(&user, (Method::DELETE, by_name), (None, "delete-1")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    assert_eq!(deleted.body, Value::Null);
    let gone = fixture.call(&user, (Method::GET, by_name), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    let id = fixture.company_id("Gone Two").await.unwrap();
    let by_id = format!("/api/v1/companies/by-id/{id}");
    let deleted = fixture.write(&user, (Method::DELETE, &by_id), (None, "delete-2")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    assert_eq!(fixture.company_id("Gone Two").await, None);
    fixture.finish().await;
}

#[tokio::test]
async fn any_signed_in_user_reads_a_currency() {
    let fixture = Fixture::new().await;
    let user = fixture.user("plain@example.com", &[]).await;
    let usd = fixture.call(&user, (Method::GET, "/api/v1/currencies/USD"), None).await;
    assert_eq!(usd.status, StatusCode::OK, "{usd:?}");
    assert_eq!(usd.body["data"]["code"], json!("USD"));
    fixture.finish().await;
}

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

#[tokio::test]
async fn the_single_tenant_settings_is_read_and_replaced() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let path = "/api/v1/tenant-settings";
    let read = fixture.call(&user, (Method::GET, path), None).await;
    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    let mut body = json!({});
    for field in SETTINGS_FIELDS {
        body[field] = read.body["data"][field].clone();
    }
    body["time_zone"] = json!("Europe/Madrid");
    let replaced = fixture.write(&user, (Method::PUT, path), (Some(&body), "settings-1")).await;
    assert_eq!(replaced.status, StatusCode::OK, "{replaced:?}");
    let again = fixture.call(&user, (Method::GET, path), None).await;
    assert_eq!(again.body["data"]["time_zone"], json!("Europe/Madrid"));
    fixture.finish().await;
}

fn assert_forbidden(reply: &common::Reply) {
    let forbidden = (StatusCode::FORBIDDEN, Some("FORBIDDEN"));
    assert_eq!((reply.status, reply.code()), forbidden, "{reply:?}");
    reply.assert_request_id_matches();
}

/// Checks a read of `path` by `user` answers exactly as a read of a record that does not exist:
/// the same status, code and message, so a refusal never tells the client the record is there.
async fn assert_reads_as_missing(fixture: &Fixture, user: &User, path: &str) {
    let hidden = fixture.call(user, (Method::GET, path), None).await;
    let missing = fixture.call(user, (Method::GET, "/api/v1/companies/No%20Such%20Co"), None).await;
    assert_eq!((missing.status, missing.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
    let shown = |reply: &common::Reply| {
        (reply.status, reply.body["error"]["code"].clone(), reply.body["error"]["message"].clone())
    };
    assert_eq!(shown(&hidden), shown(&missing), "{hidden:?}");
    hidden.assert_request_id_matches();
}

#[tokio::test]
async fn a_record_the_user_may_not_read_reads_like_a_missing_one() {
    // Rule kind: deny by default, on a read of one record (a list stays FORBIDDEN, below).
    let fixture = Fixture::new().await;
    let user = fixture.user("nobody@example.com", &[]).await;
    assert_reads_as_missing(&fixture, &user, "/api/v1/companies/Test%20Co").await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_with_no_role_granting_it_is_refused() {
    // Rule kind: deny by default. No role of the user has a rule on Company at all.
    let fixture = Fixture::new().await;
    let user = fixture.user("nobody@example.com", &[]).await;
    assert_forbidden(&fixture.call(&user, (Method::GET, COMPANIES), None).await);
    let body = company("Sneaky", "SN");
    let created = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), "sneak")).await;
    assert_forbidden(&created);
    assert_eq!(fixture.company_id("Sneaky").await, None);
    fixture.finish().await;
}

#[tokio::test]
async fn a_role_granted_only_some_rights_is_refused_the_others() {
    // Rule kind: a role's rule grants some permission types (Accounts User: read only).
    let fixture = Fixture::new().await;
    let user = fixture.user("reader@example.com", &["Accounts User"]).await;
    let path = "/api/v1/companies/Test%20Co";
    assert_eq!(fixture.call(&user, (Method::GET, path), None).await.status, StatusCode::OK);
    let patch = json!({ "tax_id": "NOPE" });
    assert_forbidden(&fixture.write(&user, (Method::PATCH, path), (Some(&patch), "p")).await);
    assert_forbidden(&fixture.write(&user, (Method::DELETE, path), (None, "d")).await);
    fixture.finish().await;
}

#[tokio::test]
async fn the_all_role_reads_currencies_but_may_not_change_them() {
    // Rule kind: the All role's rule, which every enabled user has (Currency: read only).
    let fixture = Fixture::new().await;
    let user = fixture.user("plain@example.com", &[]).await;
    let patch = json!({ "symbol": "$$" });
    let path = "/api/v1/currencies/USD";
    assert_forbidden(&fixture.write(&user, (Method::PATCH, path), (Some(&patch), "c")).await);
    fixture.finish().await;
}

/// Checks each write (replace, update, delete) to `path` by `user` answers exactly as the same
/// write to a record that does not exist, and that the record was not changed.
async fn assert_writes_read_as_missing(fixture: &Fixture, user: &User, (path, name): (&str, &str)) {
    let nowhere = "/api/v1/companies/No%20Such%20Co";
    let body = company(name, "XX");
    let patch = json!({ "tax_id": "HIDDEN" });
    let writes =
        [(Method::PUT, Some(&body)), (Method::PATCH, Some(&patch)), (Method::DELETE, None)];
    let shown = |reply: &common::Reply| {
        (reply.status, reply.body["error"]["code"].clone(), reply.body["error"]["message"].clone())
    };
    for (step, (method, body)) in writes.into_iter().enumerate() {
        let key = format!("hidden-{step}");
        let hidden = fixture.write(user, (method.clone(), path), (body, &key)).await;
        let key = format!("missing-{step}");
        let missing = fixture.write(user, (method.clone(), nowhere), (body, &key)).await;
        assert_eq!((missing.status, missing.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
        assert_eq!(shown(&hidden), shown(&missing), "{method} {hidden:?}");
        hidden.assert_request_id_matches();
    }
    let still = fixture.company_id(name).await;
    assert!(still.is_some(), "{name} was deleted");
}

#[tokio::test]
async fn a_write_to_a_record_the_user_may_not_read_reads_like_a_missing_one() {
    // Rule kind: deny by default. The user may neither read nor write any company.
    let fixture = Fixture::new().await;
    let nobody = fixture.user("nobody@example.com", &[]).await;
    assert_writes_read_as_missing(&fixture, &nobody, ("/api/v1/companies/Test%20Co", "Test Co"))
        .await;
    let by_id = format!("/api/v1/companies/by-id/{COMPANY}");
    assert_writes_read_as_missing(&fixture, &nobody, (&by_id, "Test Co")).await;
    // A create names no record: it stays a refusal.
    let body = company("Sneaky", "SN");
    let created = fixture.write(&nobody, (Method::POST, COMPANIES), (Some(&body), "c")).await;
    assert_forbidden(&created);
    fixture.finish().await;
}

#[tokio::test]
async fn a_write_refused_to_a_user_who_may_read_the_record_stays_forbidden() {
    // Rule kind: the All role's rule on Tenant Settings: every user reads it, only System
    // Managers write it. The single record exists and the user may see it, so 403.
    let fixture = Fixture::new().await;
    let user = fixture.user("plain@example.com", &[]).await;
    let path = "/api/v1/tenant-settings";
    assert_eq!(fixture.call(&user, (Method::GET, path), None).await.status, StatusCode::OK);
    let body = json!({ "time_zone": "Europe/Madrid" });
    assert_forbidden(&fixture.write(&user, (Method::PUT, path), (Some(&body), "s")).await);
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_held_to_one_company_may_not_learn_that_another_exists_by_writing_it() {
    // Rule kind: a user permission. The user may write companies, but not Other Co, which
    // they may not read either.
    let fixture = Fixture::new().await;
    let user = fixture.user("held@example.com", &["Accounts Manager"]).await;
    fixture.restrict_to_company(&user, COMPANY).await;
    let path = "/api/v1/companies/Other%20Co";
    assert_writes_read_as_missing(&fixture, &user, (path, "Other Co")).await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_permission_keeps_a_user_to_their_company() {
    // Rule kind: a user permission restricting the records of a record type (one company).
    // The store reports the other company as refused; the server answers as if it were missing.
    let fixture = Fixture::new().await;
    let user = fixture.user("held@example.com", &["Accounts Manager"]).await;
    fixture.restrict_to_company(&user, COMPANY).await;
    let own = fixture.call(&user, (Method::GET, "/api/v1/companies/Test%20Co"), None).await;
    assert_eq!(own.status, StatusCode::OK, "{own:?}");
    assert_reads_as_missing(&fixture, &user, "/api/v1/companies/Other%20Co").await;
    let listed = fixture.call(&user, (Method::GET, COMPANIES), None).await;
    assert_eq!(names(&listed), ["Test Co"]);
    fixture.finish().await;
}

/// Restricts `user` to the tenant's currency named `code`, wherever currencies appear.
async fn restrict_to_currency(fixture: &Fixture, user: &User, code: &str) {
    sqlx::query(
        "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
         SELECT tenant_id, md5(random()::text), $2, 'currency', id FROM currency \
          WHERE tenant_id = $1 AND name = $3",
    )
    .bind(TENANT)
    .bind(user.principal.user_id.0)
    .bind(code)
    .execute(&fixture.db.pool)
    .await
    .expect("add the user permission");
}

/// What a client is shown of a refused write: its status and its error object as bytes.
fn refusal_bytes(reply: &common::Reply) -> (StatusCode, Vec<u8>) {
    let error = serde_json::to_vec(&reply.body["error"]).expect("the error as JSON");
    (reply.status, error)
}

#[tokio::test]
async fn a_link_the_user_may_not_have_reads_like_a_link_to_no_record() {
    // Rule kind: a user permission on the linked record type. The user may create and change
    // companies but use only the US dollar: the euro exists and "Nowhere Dollar" does not, and
    // a create or a change naming either is refused alike, so neither tells the euro is there.
    let fixture = Fixture::new().await;
    let user = fixture.user("held@example.com", &["Accounts Manager"]).await;
    restrict_to_currency(&fixture, &user, "USD").await;
    let path = format!("{COMPANIES}/by-id/{COMPANY}");
    let mut answers = Vec::new();
    for (step, currency) in ["EUR", "Nowhere Dollar"].into_iter().enumerate() {
        let mut body = company(&format!("Euro Co {step}"), &format!("EC{step}"));
        body["default_currency"] = json!(currency);
        let key = format!("create-{step}");
        let created = fixture.write(&user, (Method::POST, COMPANIES), (Some(&body), &key)).await;
        let patch = json!({ "default_currency": currency });
        let key = format!("change-{step}");
        let changed = fixture.write(&user, (Method::PATCH, &path), (Some(&patch), &key)).await;
        for reply in [&created, &changed] {
            let invalid = (StatusCode::UNPROCESSABLE_ENTITY, Some("VALIDATION_FAILED"));
            assert_eq!((reply.status, reply.code()), invalid, "{currency}: {reply:?}");
            let issue = "names no `currency` record";
            let details = json!([{ "field": "default_currency", "issue": issue }]);
            assert_eq!(reply.body["error"]["details"], details, "{currency}: {reply:?}");
        }
        answers.push((refusal_bytes(&created), refusal_bytes(&changed)));
    }
    let [existing, missing] = answers.as_slice() else { panic!("two answers: {answers:?}") };
    assert_eq!(existing, missing);
    assert!(fixture.company_id("Euro Co 0").await.is_none(), "nothing was created");
    fixture.finish().await;
}
