// SPDX-License-Identifier: AGPL-3.0-only
//! The generic operations against the migrated database, through the application role, on the
//! platform's own record types: one test per operation on Company and Currency, links resolved
//! both ways, a list in two pages, a name taken, refusals by the permission rules and by the
//! policy, a link the user permissions refuse refused as a link to no record, and the single
//! Tenant Settings record. Built only with `--features postgres-tests`.
//! Expected values are written by hand from the seeded rows (`support`'s header).

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

#[path = "../../erpcraft-db/tests/common/mod.rs"]
mod common;
mod support;

use std::error::Error as _;

use erpcraft_api::ErrorDetail;
use erpcraft_auth::AgentKeyId;
use erpcraft_core::permissions::Refusal;
use erpcraft_records::{Key, PageRequest, RecordError, Scope};
use serde_json::json;
use sqlx::PgConnection;

use common::{
    COMPANY, FOREIGN_KEY_VIOLATION, OTHER_COMPANY, TENANT, TestDb, UNIQUE_VIOLATION, country_row,
    sqlstate, usd_row,
};
use support::{UNITED_STATES, add_user, audit_operations, body, platform, records, scope};

/// A company to create: no abbreviation, so the server gives it the initials, `LL`.
fn lipian_labs() -> erpcraft_records::Record {
    body(json!({
        "company_name": "Lipian Labs",
        "country": UNITED_STATES,
        "default_currency": "USD"
    }))
}

/// The id the first company a test creates gets: the fixture inserts companies 1 and 2 with
/// their ids given and then sets the sequence to the largest (`SYNC_IDS` in `common`), so the
/// next id it hands out is 3.
const NEW_COMPANY: i64 = 3;

/// The SQLSTATE of the database error a refusal keeps as its source.
fn cause_sqlstate(error: &RecordError) -> Option<String> {
    let cause = error.source()?.downcast_ref::<sqlx::Error>()?;
    sqlstate(cause)
}

async fn manager(conn: &mut PgConnection) -> erpcraft_auth::Principal {
    add_user(conn, TENANT, ("manager@example.com", &["System Manager"])).await
}

#[tokio::test]
async fn creates_a_company_with_links_by_name_and_reads_it_back_by_name_and_id() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let principal = manager(&mut conn).await;
    let records = records(platform());
    let company = scope(principal, "company");
    let created = records.create(&mut conn, company, lipian_labs()).await.unwrap();
    assert_eq!(created.id, Some(NEW_COMPANY));
    let id = NEW_COMPANY;
    let us = country_row(&db.pool, TENANT, "US").await;
    let usd = usd_row(&db.pool, TENANT).await;
    let expected = body(json!({
        "id": NEW_COMPANY, "name": "Lipian Labs", "company_name": "Lipian Labs", "abbr": "LL",
        "country": UNITED_STATES, "default_currency": "USD", "is_group": false,
        "parent_company": null, "tax_id": null, "date_of_establishment": null,
        "_links": {
            "country": {"id": us, "name": UNITED_STATES},
            "default_currency": {"id": usd, "name": "USD"},
            "parent_company": null
        }
    }));
    assert_eq!(created.record, expected);
    let by_name = records.read(&mut conn, company, Key::Name("Lipian Labs")).await.unwrap();
    let by_id = records.read(&mut conn, company, Key::Id(id)).await.unwrap();
    assert_eq!((by_name.record, by_id.record), (expected.clone(), expected));
    // Inside, the link holds the currency's id, not its name.
    let stored: i64 = sqlx::query_scalar("SELECT default_currency FROM company WHERE id = $1")
        .bind(id)
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(stored, usd_row(&db.pool, TENANT).await);
    assert_eq!(audit_operations(&mut conn, (TENANT, "company", id)).await, ["create"]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_write_through_an_agent_key_names_it_in_the_audit_row() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let by_hand = scope(manager(&mut conn).await, "company");
    let by_agent = Scope { agent: Some(AgentKeyId(5)), ..by_hand };
    records.create(&mut conn, by_agent, lipian_labs()).await.unwrap();
    let patch = body(json!({"tax_id": "X-1"}));
    records.update(&mut conn, by_hand, (Key::Id(NEW_COMPANY), patch)).await.unwrap();
    let keys: Vec<(Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT user_id, agent_key_id FROM audit_log ORDER BY id")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    let user = Some(by_hand.principal.user_id.0);
    assert_eq!(keys, [(user, Some(5)), (user, None)]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn updates_replaces_and_renames_a_company() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let company = scope(manager(&mut conn).await, "company");
    let created = records.create(&mut conn, company, lipian_labs()).await.unwrap();
    assert_eq!(created.id, Some(NEW_COMPANY));
    assert_eq!(created.record.get("id"), Some(&json!(NEW_COMPANY)));
    let id = NEW_COMPANY;
    let patch = body(json!({"tax_id": "X-1", "date_of_establishment": "2020-02-29"}));
    let updated = records.update(&mut conn, company, (Key::Id(id), patch)).await.unwrap();
    assert_eq!(updated.record.get("tax_id"), Some(&json!("X-1")));
    assert_eq!(updated.record.get("date_of_establishment"), Some(&json!("2020-02-29")));
    assert_eq!(updated.record.get("abbr"), Some(&json!("LL")));
    let mut whole = lipian_labs();
    whole.insert("company_name".into(), json!("Lipian Labs Ltd"));
    whole.insert("abbr".into(), json!("LLL"));
    let key = Key::Name("Lipian Labs");
    let replaced = records.replace(&mut conn, company, (key, whole)).await.unwrap();
    assert_eq!(replaced.id, Some(id));
    assert_eq!(replaced.record.get("name"), Some(&json!("Lipian Labs Ltd")));
    // Replace sets every field: the tax id and date the body left out are empty again.
    assert_eq!(replaced.record.get("tax_id"), Some(&json!(null)));
    assert_eq!(replaced.record.get("date_of_establishment"), Some(&json!(null)));
    let old_name = records.read(&mut conn, company, Key::Name("Lipian Labs")).await;
    assert!(matches!(old_name, Err(RecordError::NotFound)));
    let operations = audit_operations(&mut conn, (TENANT, "company", id)).await;
    assert_eq!(operations, ["create", "change", "change"]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn deletes_a_company_but_not_one_still_linked_to() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let company = scope(manager(&mut conn).await, "company");
    let mut child = body(json!({
        "company_name": "Lipian Labs Shop", "country": UNITED_STATES,
        "default_currency": "USD", "parent_company": "Test Co"
    }));
    child.insert("abbr".into(), json!("LLS"));
    let created = records.create(&mut conn, company, child).await.unwrap();
    assert_eq!(created.id, Some(NEW_COMPANY));
    assert_eq!(created.record.get("id"), Some(&json!(NEW_COMPANY)));
    let child_id = NEW_COMPANY;
    let refused = records.delete(&mut conn, company, Key::Id(COMPANY)).await.unwrap_err();
    assert!(matches!(refused.for_client(), RecordError::Conflict(_)), "{refused:?}");
    assert_eq!(cause_sqlstate(&refused).as_deref(), Some(FOREIGN_KEY_VIOLATION));
    records.delete(&mut conn, company, Key::Name("Lipian Labs Shop")).await.unwrap();
    let gone = records.read(&mut conn, company, Key::Id(child_id)).await;
    assert!(matches!(gone, Err(RecordError::NotFound)));
    let operations = audit_operations(&mut conn, (TENANT, "company", child_id)).await;
    assert_eq!(operations, ["create", "delete"]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn lists_companies_in_two_pages_in_id_order() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let company = scope(manager(&mut conn).await, "company");
    records.create(&mut conn, company, lipian_labs()).await.unwrap();
    let first = PageRequest { cursor: None, limit: 2, filters: &[] };
    let page = records.list(&mut conn, company, first).await.unwrap();
    let names = |records: &[erpcraft_records::Record]| -> Vec<String> {
        records.iter().map(|record| record["name"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(names(&page.records), ["Test Co", "Other Co"]);
    let cursor = page.next_cursor.expect("a third company follows");
    let next = PageRequest { cursor: Some(&cursor), limit: 2, filters: &[] };
    let page = records.list(&mut conn, company, next).await.unwrap();
    assert_eq!(names(&page.records), ["Lipian Labs"]);
    assert_eq!(page.next_cursor, None);
    let bad = PageRequest { cursor: Some("nonsense"), limit: 2, filters: &[] };
    let refused = records.list(&mut conn, company, bad).await;
    assert!(matches!(refused, Err(RecordError::BadCursor)));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn an_abbreviation_taken_is_a_conflict_naming_the_field() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let company = scope(manager(&mut conn).await, "company");
    let mut taken = lipian_labs();
    taken.insert("abbr".into(), json!("TC"));
    let refused = records.create(&mut conn, company, taken).await.unwrap_err();
    match refused.for_client() {
        RecordError::Conflict(text) => assert!(text.contains("`abbr`"), "{text}"),
        other => panic!("expected a conflict, got {other:?}"),
    }
    // The database's own error stays underneath, for the log.
    assert_eq!(cause_sqlstate(&refused).as_deref(), Some(UNIQUE_VIOLATION));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_bad_body_is_refused_naming_every_field() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let company = scope(manager(&mut conn).await, "company");
    let bad = body(json!({
        "company_name": "Bad Co", "country": "Atlantis", "default_currency": "USD",
        "is_group": "no", "colour": "red"
    }));
    let Err(RecordError::Invalid(details)) = records.create(&mut conn, company, bad).await else {
        panic!("expected the body to be refused");
    };
    let mut fields: Vec<&str> = details.iter().map(|detail| detail.field.as_str()).collect();
    fields.sort_unstable();
    assert_eq!(fields, ["colour", "is_group"]);
    let unknown = body(json!({
        "company_name": "Bad Co", "country": "Atlantis", "default_currency": "USD"
    }));
    let Err(RecordError::Invalid(details)) = records.create(&mut conn, company, unknown).await
    else {
        panic!("expected the link to be refused");
    };
    assert_eq!(details.first().map(|detail| detail.field.as_str()), Some("country"));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_caller_without_the_right_learns_nothing_of_link_names() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let nobody = add_user(&mut conn, TENANT, ("nobody@example.com", &[])).await;
    let reader = add_user(&mut conn, TENANT, ("reader@example.com", &["Accounts User"])).await;
    let unknown = || {
        body(json!({
            "company_name": "Bad Co", "country": "Atlantis", "default_currency": "USD"
        }))
    };
    // No rule for Company at all, and a rule that grants read only: both are refused before
    // the unknown country is looked up, so neither learns it does not exist.
    for principal in [nobody, reader] {
        let created = records.create(&mut conn, scope(principal, "company"), unknown()).await;
        assert!(matches!(created, Err(RecordError::Refused(Refusal::NoRule))), "{created:?}");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_permission_rules_refuse_what_they_do_not_grant() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let reader = add_user(&mut conn, TENANT, ("reader@example.com", &["Accounts User"])).await;
    let nobody = add_user(&mut conn, TENANT, ("nobody@example.com", &[])).await;
    let company = scope(reader, "company");
    // Accounts User may read companies but not create them.
    let created = records.create(&mut conn, company, lipian_labs()).await;
    assert!(matches!(created, Err(RecordError::Refused(Refusal::NoRule))), "{created:?}");
    assert!(records.read(&mut conn, company, Key::Id(COMPANY)).await.is_ok());
    let read = records.read(&mut conn, scope(nobody, "company"), Key::Id(COMPANY)).await;
    assert!(matches!(read, Err(RecordError::Refused(Refusal::NoRule))), "{read:?}");
    // A user permission limits the reader to Test Co: Other Co is refused and left off lists.
    sqlx::query(
        "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
         VALUES ($1, 'reader-test-co', $2, 'company', $3)",
    )
    .bind(TENANT)
    .bind(reader.user_id.0)
    .bind(COMPANY)
    .execute(&mut conn)
    .await
    .unwrap();
    let other = records.read(&mut conn, company, Key::Id(OTHER_COMPANY)).await;
    assert!(matches!(other, Err(RecordError::Refused(Refusal::RestrictedRecord))), "{other:?}");
    let request = PageRequest { cursor: None, limit: 10, filters: &[] };
    let page = records.list(&mut conn, company, request).await;
    let listed = page.unwrap().records;
    let ids: Vec<i64> = listed.iter().map(|record| record["id"].as_i64().unwrap()).collect();
    assert_eq!(ids, [COMPANY]);
    drop(conn);
    db.drop_db().await;
}

/// The detail of a link `field` to a record of `target` the caller can't have, whether the tenant
/// has no such record or the user permissions refuse it (#45).
fn names_no(field: &str, target: &str) -> ErrorDetail {
    ErrorDetail { field: field.to_owned(), issue: format!("names no `{target}` record") }
}

#[tokio::test]
async fn a_link_the_user_may_not_have_is_refused_as_a_link_to_no_record() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let held = add_user(&mut conn, TENANT, ("held@example.com", &["Accounts Manager"])).await;
    // The user may use the US dollar only: the euro exists, "Nowhere Dollar" does not.
    sqlx::query(
        "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
         SELECT tenant_id, 'held-usd', $2, 'currency', id FROM currency \
          WHERE tenant_id = $1 AND name = 'USD'",
    )
    .bind(TENANT)
    .bind(held.user_id.0)
    .execute(&mut conn)
    .await
    .unwrap();
    let company = scope(held, "company");
    for currency in ["EUR", "Nowhere Dollar"] {
        let patch = body(json!({"default_currency": currency}));
        let changed = records.update(&mut conn, company, (Key::Id(COMPANY), patch)).await;
        let Err(RecordError::Invalid(details)) = changed else { panic!("{currency}: {changed:?}") };
        assert_eq!(details, [names_no("default_currency", "currency")], "{currency}");
    }
    // A refused link and a missing one at once: both named, in the order of the form.
    let both = body(json!({"default_currency": "EUR", "parent_company": "Nobody Inc"}));
    let changed = records.update(&mut conn, company, (Key::Id(COMPANY), both)).await;
    let Err(RecordError::Invalid(details)) = changed else { panic!("{changed:?}") };
    let expected =
        [names_no("default_currency", "currency"), names_no("parent_company", "company")];
    assert_eq!(details, expected);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_currency_changes_only_where_iso_leaves_it_open() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let currency = scope(manager(&mut conn).await, "currency");
    // The application role may update only some columns of `currency`: writing only what
    // changed keeps the others out of the statement.
    let patch = body(json!({"symbol": "$"}));
    let updated = records.update(&mut conn, currency, (Key::Name("USD"), patch)).await.unwrap();
    assert_eq!(updated.record.get("symbol"), Some(&json!("$")));
    assert_eq!(updated.record.get("numeric_code"), Some(&json!(840)));
    let recoded = body(json!({"code": "USX"}));
    let refused = records.update(&mut conn, currency, (Key::Name("USD"), recoded)).await;
    let Err(RecordError::Invalid(details)) = refused else { panic!("{refused:?}") };
    let fields: Vec<&str> = details.iter().map(|detail| detail.field.as_str()).collect();
    assert_eq!(fields, ["code"]);
    let new = body(json!({"code": "XTS", "numeric_code": 963, "currency_name": "Test"}));
    let created = records.create(&mut conn, currency, new).await;
    assert!(matches!(created, Err(RecordError::NotAllowedHere(_))), "{created:?}");
    let deleted = records.delete(&mut conn, currency, Key::Name("USD")).await;
    assert!(matches!(deleted, Err(RecordError::NotAllowedHere(_))), "{deleted:?}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_tenant_settings_are_read_and_replaced_as_one_record() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let principal = manager(&mut conn).await;
    let settings = scope(principal, "tenant_settings");
    let read = records.read(&mut conn, settings, Key::Single).await.unwrap();
    assert_eq!(read.id, None);
    assert_eq!(read.record.get("time_zone"), Some(&json!("Etc/UTC")));
    assert_eq!(read.record.get("default_currency"), Some(&json!(null)));
    let whole = body(json!({
        "locale": "de-DE", "time_zone": "Europe/Berlin", "date_format": "dd.mm.yyyy",
        "time_format": "HH:mm", "first_day_of_the_week": "Monday", "default_currency": "EUR",
        "country": null
    }));
    let replaced = records.replace(&mut conn, settings, (Key::Single, whole)).await.unwrap();
    assert_eq!(replaced.record.get("default_currency"), Some(&json!("EUR")));
    assert_eq!(replaced.record.get("first_day_of_the_week"), Some(&json!("Monday")));
    assert!(!replaced.record.contains_key("id") && !replaced.record.contains_key("name"));
    // The single record is keyed by its tenant, so its audit rows carry the tenant's id.
    let operations = audit_operations(&mut conn, (TENANT, "tenant_settings", TENANT)).await;
    assert_eq!(operations, ["change"]);
    let request = PageRequest { cursor: None, limit: 1, filters: &[] };
    let listed = records.list(&mut conn, settings, request).await;
    assert!(matches!(listed, Err(RecordError::NotAllowedHere(_))));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn attachments_are_not_deleted_through_the_generic_path() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let attachment = scope(manager(&mut conn).await, "attachment");
    // Refused before any lookup: erpcraft-files owns the delete (Write on the parent record,
    // then the stored content's sweep).
    let deleted = records.delete(&mut conn, attachment, Key::Id(1)).await;
    assert!(matches!(deleted, Err(RecordError::NotAllowedHere(_))), "{deleted:?}");
    drop(conn);
    db.drop_db().await;
}
