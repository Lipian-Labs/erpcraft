// SPDX-License-Identifier: AGPL-3.0-only
//! The audit row's size limit against the migrated database (#26): a change far past
//! `erpcraft_core::audit::MAX_CHANGES_BYTES` still writes its one row, in the change's own
//! transaction, with the large value left out and marked `omitted`, the small one kept and every
//! field's name there; and a record's history reads the marker back. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_audit::{Actor, Entry, HistoryRequest, Page, history, record};
use erpcraft_auth::{Principal, TenantId, UserId};
use erpcraft_core::audit::{Event, MAX_CHANGES_BYTES, Record, Values};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

use common::{COMPANY, TENANT, TestDb};

fn values(json: Value) -> Values {
    match json {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// Creates a user of `TENANT` who may read companies.
async fn add_reader(conn: &mut PgConnection) -> Principal {
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO \"user\" (tenant_id, name, email, full_name, user_type) \
         VALUES ($1, 'reader@example.com', 'reader@example.com', 'Test User', 'Staff') \
         RETURNING id",
    )
    .bind(TENANT)
    .fetch_one(&mut *conn)
    .await
    .expect("create the user");
    sqlx::query(
        "INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
         SELECT $1, $2, 1, id FROM \"role\" WHERE tenant_id = $1 AND role_name = 'Accounts User'",
    )
    .bind(TENANT)
    .bind(user)
    .execute(&mut *conn)
    .await
    .expect("give the role");
    Principal { tenant_id: TenantId(TENANT), user_id: UserId(user) }
}

#[tokio::test]
async fn a_change_past_the_limit_keeps_its_row_with_the_large_value_marked_omitted() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let schema = erpcraft_core::platform_schema().expect("the platform schema is accepted");
    let reader = add_reader(&mut conn).await;
    // A tax id twice the limit (no request could send it: the writer is called directly).
    let huge = "x".repeat(MAX_CHANGES_BYTES.saturating_mul(2));
    let old = values(json!({"abbr": "TC", "tax_id": null}));
    let new = values(json!({"abbr": "TCO", "tax_id": huge}));
    let event = Event::Change {
        old: Record { name: "Test Co", values: &old },
        new: Record { name: "Test Co", values: &new },
    };
    let entry = Entry {
        tenant: TenantId(TENANT),
        actor: Actor::User(reader.user_id),
        agent: None,
        record_type: "company",
        record_id: COMPANY,
        event,
    };
    let mut tx = conn.begin().await.expect("begin");
    let id = record(&mut tx, &schema, &entry).await.expect("the row is written, never refused");
    assert!(id.is_some());
    tx.commit().await.expect("commit");

    let stored: Vec<i64> =
        sqlx::query_scalar("SELECT octet_length(changes::text)::bigint FROM audit_log")
            .fetch_all(&mut conn)
            .await
            .expect("read the row's size");
    let [size] = stored.as_slice() else { panic!("one row: {stored:?}") };
    assert!(*size < i64::try_from(MAX_CHANGES_BYTES).unwrap(), "{size}");

    let request = HistoryRequest {
        principal: reader,
        record_type: "company",
        record_id: COMPANY,
        page: Page::default(),
    };
    let rows = history(&mut conn, &schema, &request).await.expect("the reader's history");
    let [row] = rows.as_slice() else { panic!("one row: {rows:?}") };
    let changes = serde_json::to_value(&row.changes).expect("changes as JSON");
    let expected = json!({"fields": [
        {"kind": "value", "field": "abbr", "old": "TC", "new": "TCO"},
        {"kind": "omitted", "field": "tax_id"},
    ], "rows": []});
    assert_eq!(changes, expected);
    drop(conn);
    db.drop_db().await;
}
