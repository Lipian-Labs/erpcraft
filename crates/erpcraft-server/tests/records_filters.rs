// SPDX-License-Identifier: AGPL-3.0-only
//! The list route's field filters (#131), end to end against a real Postgres: each operator on
//! each kind of field a company has (data, link, check, date) and on a currency's int; refused
//! filters answered `BAD_REQUEST` before anything is read (before the permission check too);
//! paging through a filtered list with its cursor; and a user restricted by user permissions
//! seeing no more through a filter than without one. Built only with `--features
//! postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::{COMPANY, Fixture, OTHER_COMPANY, Reply, US, User};

const COMPANIES: &str = "/api/v1/companies";
const SYSTEM_MANAGER: &str = "System Manager";
const ACCOUNTS_USER: &str = "Accounts User";

/// The seeded companies, in id order.
const SEEDED: [&str; 2] = ["Test Co", "Other Co"];

/// `filters`, a JSON array, as the `filters` query value: every byte but letters and digits
/// percent-encoded.
fn encoded(filters: &Value) -> String {
    let mut text = String::new();
    for byte in filters.to_string().bytes() {
        if byte.is_ascii_alphanumeric() {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

/// The list at `path` with `filters` and `rest` (more query pairs, or nothing).
fn filtered(path: &str, filters: &Value, rest: &str) -> String {
    format!("{path}?filters={}{rest}", encoded(filters))
}

/// The names of a list's records, in the order given.
fn names(reply: &Reply) -> Vec<String> {
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    reply.body["data"]
        .as_array()
        .expect("a list's data is an array")
        .iter()
        .map(|record| record["name"].as_str().expect("a name").to_owned())
        .collect()
}

/// The names `user` lists at `path` with `filters`.
async fn listed(fixture: &Fixture, user: &User, (path, filters): (&str, Value)) -> Vec<String> {
    let uri = filtered(path, &filters, "");
    names(&fixture.call(user, (Method::GET, &uri), None).await)
}

/// Creates a company named `name` with `abbr` and the other fields in `more` as `user`.
async fn create(fixture: &Fixture, user: &User, (name, abbr, more): (&str, &str, Value)) {
    let mut body = json!({
        "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD",
    });
    for (field, value) in more.as_object().expect("an object") {
        body[field] = value.clone();
    }
    let key = format!("create-{abbr}");
    let reply = fixture.write(user, (Method::POST, COMPANIES), (Some(&body), &key)).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{reply:?}");
}

/// Sets company `id`'s tax id to `tax_id` as `user`.
async fn set_tax_id(fixture: &Fixture, user: &User, (id, tax_id): (i64, &str)) {
    let uri = format!("{COMPANIES}/by-id/{id}");
    let patch = json!({ "tax_id": tax_id });
    let key = format!("tax-{id}");
    let reply = fixture.write(user, (Method::PATCH, &uri), (Some(&patch), &key)).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
}

/// `names` as owned strings, to compare with a list.
fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[tokio::test]
async fn each_operator_lists_only_the_records_that_match() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let acme = json!({
        "tax_id": "OPEN", "default_currency": "EUR", "is_group": true,
        "date_of_establishment": "2020-01-15",
    });
    create(&fixture, &manager, ("Acme Ltd", "AL", acme)).await;
    create(&fixture, &manager, ("Beta Ltd", "BL", json!({ "tax_id": "CLOSED" }))).await;
    create(&fixture, &manager, ("Gamma Ltd", "GL", json!({}))).await;
    let [test_co, other_co] = SEEDED;
    let without_tax_id = [test_co, other_co, "Gamma Ltd"];

    for (filters, expected) in [
        (json!([{"field": "tax_id", "op": "eq", "value": "OPEN"}]), owned(&["Acme Ltd"])),
        (
            json!([{"field": "tax_id", "op": "ne", "value": "OPEN"}]),
            owned(&[test_co, other_co, "Beta Ltd", "Gamma Ltd"]),
        ),
        (
            json!([{"field": "tax_id", "op": "in", "value": ["OPEN", "CLOSED"]}]),
            owned(&["Acme Ltd", "Beta Ltd"]),
        ),
        (
            json!([{"field": "tax_id", "op": "in", "value": ["CLOSED", null]}]),
            owned(&[test_co, other_co, "Beta Ltd", "Gamma Ltd"]),
        ),
        (json!([{"field": "tax_id", "op": "eq", "value": null}]), owned(&without_tax_id)),
        (
            json!([{"field": "tax_id", "op": "ne", "value": null}]),
            owned(&["Acme Ltd", "Beta Ltd"]),
        ),
        (
            json!([{"field": "default_currency", "op": "eq", "value": "EUR"}]),
            owned(&["Acme Ltd"]),
        ),
        (json!([{"field": "is_group", "op": "eq", "value": true}]), owned(&["Acme Ltd"])),
        (
            json!([{"field": "date_of_establishment", "op": "eq", "value": "2020-01-15"}]),
            owned(&["Acme Ltd"]),
        ),
        (
            json!([
                {"field": "tax_id", "op": "ne", "value": null},
                {"field": "default_currency", "op": "eq", "value": "USD"},
            ]),
            owned(&["Beta Ltd"]),
        ),
        (json!([]), owned(&[test_co, other_co, "Acme Ltd", "Beta Ltd", "Gamma Ltd"])),
    ] {
        let found = listed(&fixture, &manager, (COMPANIES, filters.clone())).await;
        assert_eq!(found, expected, "{filters}");
    }
    let euro = json!([{"field": "numeric_code", "op": "eq", "value": 978}]);
    assert_eq!(listed(&fixture, &manager, ("/api/v1/currencies", euro)).await, ["EUR"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_refused_filter_is_a_bad_request_before_anything_is_read() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let nobody = fixture.user("nobody@example.com", &[]).await;
    let many: Vec<Value> =
        (0..17).map(|_| json!({"field": "tax_id", "op": "eq", "value": "x"})).collect();
    let refused = [
        filtered(COMPANIES, &json!([{"field": "no_such_field", "op": "eq", "value": "x"}]), ""),
        filtered("/api/v1/users", &json!([{"field": "roles", "op": "eq", "value": "x"}]), ""),
        filtered(COMPANIES, &json!([{"field": "is_group", "op": "eq", "value": "yes"}]), ""),
        filtered(COMPANIES, &json!([{"field": "tax_id", "op": "eq", "value": 5}]), ""),
        filtered(COMPANIES, &json!([{"field": "tax_id", "op": "eq", "value": ["x"]}]), ""),
        filtered(COMPANIES, &json!([{"field": "tax_id", "op": "in", "value": []}]), ""),
        filtered(
            COMPANIES,
            &json!([{"field": "date_of_establishment", "op": "eq", "value": "15.01.2020"}]),
            "",
        ),
        filtered(COMPANIES, &json!([{"field": "tax_id", "op": "like", "value": "x%"}]), ""),
        filtered(COMPANIES, &Value::Array(many), ""),
        format!("{COMPANIES}?filters=not-json"),
        filtered(
            &format!("{COMPANIES}/by-id/{COMPANY}/history"),
            &json!([{"field": "tax_id", "op": "eq", "value": "x"}]),
            "",
        ),
    ];
    for uri in &refused {
        let reply = fixture.call(&manager, (Method::GET, uri), None).await;
        assert_eq!((reply.status, reply.code()), (StatusCode::BAD_REQUEST, Some("BAD_REQUEST")));
    }
    // A user with no right on companies: a bad filter is refused before the permission is
    // read, a good one meets the permission's refusal.
    let unknown = filtered(COMPANIES, &json!([{"field": "nope", "op": "eq", "value": 1}]), "");
    let reply = fixture.call(&nobody, (Method::GET, &unknown), None).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{reply:?}");
    let good = filtered(COMPANIES, &json!([{"field": "tax_id", "op": "eq", "value": "x"}]), "");
    let reply = fixture.call(&nobody, (Method::GET, &good), None).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN, "{reply:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_filtered_list_pages_with_its_cursor() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    for (name, abbr, tax_id) in [
        ("Acme Ltd", "AL", "OPEN"),
        ("Beta Ltd", "BL", "CLOSED"),
        ("Gamma Ltd", "GL", "OPEN"),
        ("Delta Ltd", "DL", "CLOSED"),
        ("Epsilon Ltd", "EL", "OPEN"),
    ] {
        create(&fixture, &manager, (name, abbr, json!({ "tax_id": tax_id }))).await;
    }
    let open = json!([{"field": "tax_id", "op": "eq", "value": "OPEN"}]);

    let page = filtered(COMPANIES, &open, "&limit=2");
    let first = fixture.call(&manager, (Method::GET, &page), None).await;
    assert_eq!(names(&first), ["Acme Ltd", "Gamma Ltd"]);
    assert_eq!(first.body["meta"]["has_more"], json!(true));
    let cursor = first.body["meta"]["cursor"].as_str().expect("a cursor").to_owned();
    let next = filtered(COMPANIES, &open, &format!("&limit=2&cursor={cursor}"));
    let second = fixture.call(&manager, (Method::GET, &next), None).await;
    assert_eq!(names(&second), ["Epsilon Ltd"]);
    assert_eq!(second.body["meta"]["has_more"], json!(false));
    assert_eq!(second.body["meta"]["cursor"], Value::Null);
    fixture.finish().await;
}

#[tokio::test]
async fn a_restricted_user_sees_no_more_through_a_filter() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let reader = fixture.user("reader@example.com", &[ACCOUNTS_USER]).await;
    fixture.restrict_to_company(&reader, OTHER_COMPANY).await;
    set_tax_id(&fixture, &manager, (COMPANY, "OPEN")).await;
    set_tax_id(&fixture, &manager, (OTHER_COMPANY, "OPEN")).await;
    let [test_co, other_co] = SEEDED;

    let open = json!([{"field": "tax_id", "op": "eq", "value": "OPEN"}]);
    assert_eq!(listed(&fixture, &manager, (COMPANIES, open.clone())).await, [test_co, other_co]);
    assert_eq!(listed(&fixture, &reader, (COMPANIES, open)).await, [other_co]);
    let not_closed = json!([{"field": "tax_id", "op": "ne", "value": "CLOSED"}]);
    assert_eq!(listed(&fixture, &reader, (COMPANIES, not_closed)).await, [other_co]);
    let either = json!([{"field": "abbr", "op": "in", "value": ["TC", "OC"]}]);
    assert_eq!(listed(&fixture, &reader, (COMPANIES, either)).await, [other_co]);
    let hidden = json!([{"field": "abbr", "op": "eq", "value": "TC"}]);
    assert!(listed(&fixture, &reader, (COMPANIES, hidden)).await.is_empty());
    fixture.finish().await;
}
