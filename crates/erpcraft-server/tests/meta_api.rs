// SPDX-License-Identifier: AGPL-3.0-only
//! The descriptions of record types against a real Postgres: the record types a System Manager
//! and a user with rights on one record type see; Company's list columns and form section, as
//! Company's definition gives them (written out by hand here); a single record type without a
//! list; an unknown, a child and a forbidden record type answered byte for byte alike; no
//! token answered 401; and rights that differ between users. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::{Fixture, TENANT, User, request};

const RECORD_TYPES: &str = "/api/v1/meta/record-types";
const COMPANY: &str = "/api/v1/meta/record-types/company";

const SYSTEM_MANAGER: &str = "System Manager";
const ACCOUNTS_USER: &str = "Accounts User";
const ACCOUNTS_MANAGER: &str = "Accounts Manager";

/// Rights with only `granted` set, as the wire writes them.
fn rights(granted: &[&str]) -> Value {
    let names =
        ["read", "write", "create", "delete", "submit", "cancel", "amend", "report", "export"];
    let flags = names.iter().map(|name| ((*name).to_owned(), json!(granted.contains(name))));
    Value::Object(flags.collect())
}

fn data(reply: &common::Reply) -> &Value {
    &reply.body["data"]
}

fn names(reply: &common::Reply) -> Vec<&str> {
    let listed = data(reply).as_array().expect("the list's data is an array");
    listed.iter().map(|entry| entry["name"].as_str().expect("each entry has a name")).collect()
}

/// Takes from every enabled user the rules the standard role `All` holds (Currency and Tenant
/// Settings read), so a user's roles alone decide what they see.
async fn drop_all_role_rules(fixture: &Fixture) {
    sqlx::query(
        "DELETE FROM permission_rule WHERE tenant_id = $1 AND \"role\" = \
         (SELECT id FROM \"role\" WHERE tenant_id = $1 AND role_name = 'All')",
    )
    .bind(TENANT)
    .execute(&fixture.db.pool)
    .await
    .expect("drop the All role's rules");
}

async fn get(fixture: &Fixture, user: &User, path: &str) -> common::Reply {
    let reply = fixture.call(user, (Method::GET, path), None).await;
    reply.assert_request_id_matches();
    reply
}

#[tokio::test]
async fn a_system_manager_sees_every_record_type_with_a_rule_for_the_role_by_name() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let reply = get(&fixture, &manager, RECORD_TYPES).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    // Country has no default rule, Has Role is a child record type: neither is listed.
    let expected = [
        "attachment",
        "company",
        "currency",
        "permission_rule",
        "role",
        "tenant_settings",
        "user",
        "user_permission",
    ];
    assert_eq!(names(&reply), expected);
    assert_eq!(reply.body["meta"]["cursor"], Value::Null);
    let listed = data(&reply).as_array().unwrap();
    let company = listed.iter().find(|entry| entry["name"] == "company").unwrap();
    assert_eq!(
        company,
        &json!({
            "name": "company",
            "label": "Company",
            "path": "companies",
            "kind": "standalone",
            "rights": rights(&["read", "write", "create", "delete", "report"]),
            "owner_only": rights(&[])
        })
    );
    let settings = listed.iter().find(|entry| entry["name"] == "tenant_settings").unwrap();
    assert_eq!(
        (&settings["path"], &settings["kind"], &settings["rights"]),
        (&json!("tenant-settings"), &json!("single"), &rights(&["read", "write"]))
    );
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_with_rights_on_one_record_type_sees_only_that_one() {
    let fixture = Fixture::new().await;
    drop_all_role_rules(&fixture).await;
    let clerk = fixture.user("clerk@example.com", &[ACCOUNTS_USER]).await;
    let reply = get(&fixture, &clerk, RECORD_TYPES).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    assert_eq!(names(&reply), ["company"]);
    assert_eq!(data(&reply)[0]["rights"], rights(&["read"]));
    let nobody = fixture.user("nobody@example.com", &[]).await;
    let reply = get(&fixture, &nobody, RECORD_TYPES).await;
    assert_eq!((reply.status, data(&reply)), (StatusCode::OK, &json!([])));
    fixture.finish().await;
}

#[tokio::test]
async fn companys_description_has_its_definitions_columns_and_section() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let reply = get(&fixture, &manager, COMPANY).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    let described = data(&reply);
    let data_140 = json!({"type": "data", "max_length": 140});
    let expected_list = json!({
        "record_type": "company",
        "label": "Company",
        "columns": [
            {"field": "name", "label": "Name", "kind": data_140},
            {"field": "company_name", "label": "Company", "kind": data_140},
            {"field": "abbr", "label": "Abbr", "kind": {"type": "data", "max_length": 10}}
        ]
    });
    let field = |name: &str, label: &str, kind: Value, required: bool| {
        json!({"name": name, "label": label, "kind": kind, "required": required,
               "read_only": false, "columns": null})
    };
    let link = |target: &str| json!({"type": "link", "target": target});
    let date = json!({"type": "date"});
    let expected_form = json!({
        "record_type": "company",
        "label": "Company",
        "sections": [{"label": null, "fields": [
            field("company_name", "Company", data_140.clone(), true),
            field("abbr", "Abbr", json!({"type": "data", "max_length": 10}), true),
            field("country", "Country", link("country"), true),
            field("default_currency", "Default Currency", link("currency"), true),
            field("is_group", "Is Group", json!({"type": "check", "default": false}), false),
            field("parent_company", "Parent Company", link("company"), false),
            field("tax_id", "Tax ID", data_140.clone(), false),
            field("date_of_establishment", "Date of Establishment", date, false)
        ]}]
    });
    assert_eq!(described["list_view"], expected_list);
    assert_eq!(described["form_view"], expected_form);
    assert_eq!(
        (&described["name"], &described["path"], &described["kind"]),
        (&json!("company"), &json!("companies"), &json!("standalone"))
    );
    let every_field = [
        "company_name",
        "abbr",
        "country",
        "default_currency",
        "is_group",
        "parent_company",
        "tax_id",
        "date_of_establishment",
    ];
    let expected_fields: Vec<Value> = every_field
        .iter()
        .map(|name| json!({"field": name, "read": true, "write": true}))
        .collect();
    assert_eq!(described["fields"], json!(expected_fields));
    fixture.finish().await;
}

#[tokio::test]
async fn a_single_record_type_is_described_without_a_list() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let reply = get(&fixture, &manager, "/api/v1/meta/record-types/tenant_settings").await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    assert_eq!(data(&reply)["list_view"], Value::Null);
    assert_eq!(data(&reply)["form_view"]["label"], "Tenant Settings");
    assert_eq!(data(&reply)["kind"], "single");
    fixture.finish().await;
}

#[tokio::test]
async fn unknown_child_and_forbidden_record_types_are_answered_alike() {
    let fixture = Fixture::new().await;
    let clerk = fixture.user("clerk@example.com", &[ACCOUNTS_USER]).await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let forbidden = get(&fixture, &clerk, "/api/v1/meta/record-types/user").await;
    let unknown = get(&fixture, &clerk, "/api/v1/meta/record-types/no_such_type").await;
    let child = get(&fixture, &manager, "/api/v1/meta/record-types/has_role").await;
    let no_rule = get(&fixture, &manager, "/api/v1/meta/record-types/country").await;
    let expected_error =
        json!({"code": "NOT_FOUND", "message": "No such record type.", "details": []});
    for reply in [&forbidden, &unknown, &child, &no_rule] {
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{reply:?}");
        assert_eq!(reply.body["error"], expected_error, "{reply:?}");
        assert_eq!(reply.body["data"], Value::Null, "{reply:?}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn no_token_is_refused_401() {
    let fixture = Fixture::new().await;
    for path in [RECORD_TYPES, COMPANY] {
        let reply = fixture.send(request(None, (Method::GET, path), (None, None))).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{reply:?}");
        assert_eq!(reply.code(), Some("UNAUTHENTICATED"));
    }
    fixture.finish().await;
}

#[tokio::test]
async fn rights_differ_between_users_as_their_roles_rules_do() {
    let fixture = Fixture::new().await;
    let clerk = fixture.user("clerk@example.com", &[ACCOUNTS_USER]).await;
    let accountant = fixture.user("accountant@example.com", &[ACCOUNTS_MANAGER]).await;
    let read_only = get(&fixture, &clerk, COMPANY).await;
    let manages = get(&fixture, &accountant, COMPANY).await;
    assert_eq!(data(&read_only)["rights"], rights(&["read"]));
    let all_but_submit = ["read", "write", "create", "delete", "report", "export"];
    assert_eq!(data(&manages)["rights"], rights(&all_but_submit));
    let field = |reply: &common::Reply| data(reply)["fields"][0].clone();
    assert_eq!(field(&read_only), json!({"field": "company_name", "read": true, "write": false}));
    assert_eq!(field(&manages), json!({"field": "company_name", "read": true, "write": true}));
    // The same views for both: only the rights differ.
    assert_eq!(data(&read_only)["form_view"], data(&manages)["form_view"]);
    fixture.finish().await;
}
