// SPDX-License-Identifier: AGPL-3.0-only
//! A delete's link ids against the migrated database
//! (`migrations/20261231090000_audit_log_link_ids.sql`, #49): erpcraft-audit's `record`, run as
//! the application role, keeps on a delete's row the ids of the record's links from its
//! `_links`, and nothing on any other operation's; the table's checks refuse link ids on another
//! operation and ones that are not an object of numbers and nulls. Built only with
//! `--features postgres-tests`.
//!
//! The tests live here, not in erpcraft-audit, because they need this crate's migrated test
//! databases (`common`), as `audit_log.rs` does.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_audit::{Actor, Entry, record};
use erpcraft_auth::TenantId;
use erpcraft_core::audit::{Event, Record, Values};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

use common::{CHECK_VIOLATION, COMPANY, TENANT, TestDb, sqlstate};

fn values(json: Value) -> Values {
    match json {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// The seeded company as the store reads it: its link fields by name, and their ids in `_links`.
fn company_as_read() -> Values {
    values(json!({
        "company_name": "Test Co", "abbr": "TC", "country": "US", "default_currency": "USD",
        "parent_company": null,
        "_links": {
            "country": {"id": 5, "name": "US"},
            "default_currency": {"id": 7, "name": "USD"},
            "parent_company": null
        }
    }))
}

/// Writes `event` on `TENANT`'s `COMPANY` as the system, committed.
async fn write(conn: &mut PgConnection, event: Event<'_>) {
    let entry = Entry {
        tenant: TenantId(TENANT),
        actor: Actor::System("seeding"),
        agent: None,
        record_type: "company",
        record_id: COMPANY,
        event,
    };
    let schema = erpcraft_core::platform_schema().expect("the platform schema is accepted");
    let mut tx = conn.begin().await.expect("begin");
    record(&mut tx, &schema, &entry).await.expect("write the audit row");
    tx.commit().await.expect("commit");
}

/// Every row's operation and link ids, oldest first.
async fn link_ids(conn: &mut PgConnection) -> Vec<(String, Option<Value>)> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT operation::text, link_ids::text FROM audit_log WHERE tenant_id = $1 ORDER BY id",
    )
    .bind(TENANT)
    .fetch_all(conn)
    .await
    .expect("read the rows");
    rows.into_iter()
        .map(|(operation, ids)| {
            (operation, ids.map(|text| serde_json::from_str(&text).expect("JSON")))
        })
        .collect()
}

#[tokio::test]
async fn a_delete_keeps_its_links_ids_and_no_other_operation_does() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let old = company_as_read();
    let mut new = old.clone();
    new.insert("abbr".to_owned(), json!("TCO"));
    let (was, is) =
        (Record { name: "Test Co", values: &old }, Record { name: "Test Co", values: &new });
    write(&mut conn, Event::Change { old: was, new: is }).await;
    write(&mut conn, Event::Delete(was)).await;
    let expected = json!({"country": 5, "default_currency": 7, "parent_company": null});
    assert_eq!(
        link_ids(&mut conn).await,
        [("change".to_owned(), None), ("delete".to_owned(), Some(expected))]
    );
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn link_ids_on_another_operation_or_of_another_shape_are_refused() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let insert = "INSERT INTO audit_log \
                      (tenant_id, record_type, record_id, operation, system_actor, changes, \
                       link_ids) \
                  VALUES ($1, 'company', 1, $2, 'seeding', '{}', $3::jsonb)";
    for (operation, ids) in [
        ("change", r#"{"country": 5}"#),
        ("delete", "[5]"),
        ("delete", r#"{"country": "US"}"#),
        ("delete", r#"{"country": {"id": 5}}"#),
    ] {
        let error = sqlx::query(insert)
            .bind(TENANT)
            .bind(operation)
            .bind(ids)
            .execute(&mut conn)
            .await
            .expect_err(ids);
        assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION), "{operation} {ids}");
    }
    sqlx::query(insert)
        .bind(TENANT)
        .bind("delete")
        .bind(r#"{"country": 5, "parent_company": null}"#)
        .execute(&mut conn)
        .await
        .expect("a delete's link ids are written");
    drop(conn);
    db.drop_db().await;
}
