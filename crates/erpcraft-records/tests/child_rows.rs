// SPDX-License-Identifier: AGPL-3.0-only
//! Child rows and the field kinds the platform's own record types do not use, against the
//! migrated database: a made-up `job` record type (named by a field, with money, a date, a link
//! and a table of rows that link too) is added to the platform schema with the migration
//! `erpcraft_meta::alter_tables` writes, and the generic operations create, change and read it;
//! a change of its rows alone moves the record's version on. Its links read with their ids
//! (`_links`), in the record and in each row; `link_ids` tests writing by them.
//! Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

#[path = "../../erpcraft-db/tests/common/mod.rs"]
mod common;
mod support;

use erpcraft_records::{Key, RecordError};
use serde_json::json;
use sqlx::Connection;

use common::{COMPANY, OTHER_COMPANY, TENANT, TestDb, usd_row};
use support::{
    add_job_tables, add_user, audit_operations, body, grant_system_manager, records,
    schema_with_jobs, scope,
};

/// The id of the first job: the table is made fresh by each test.
const FIRST_JOB: i64 = 1;

#[tokio::test]
async fn rows_and_their_links_are_written_read_and_replaced() {
    let db = TestDb::new().await;
    let schema = schema_with_jobs();
    add_job_tables(&db, &schema).await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("jobs@example.com", &["System Manager"])).await;
    grant_system_manager(&mut conn, TENANT, "job").await;
    let records = records(schema);
    let job = scope(principal, "job");
    let new = body(json!({
        "job_name": "Brackets", "company": "Test Co", "currency": "USD", "amount": "12050",
        "due": "2026-12-31",
        "lines": [{"company": "Other Co", "qty": 4}, {"qty": 1}]
    }));
    let created = records.create(&mut conn, job, new).await.unwrap();
    // The job table is new in this database: its identity hands out 1 first.
    assert_eq!(created.id, Some(FIRST_JOB));
    let id = FIRST_JOB;
    let usd = usd_row(&db.pool, TENANT).await;
    let expected = body(json!({
        "id": FIRST_JOB, "name": "Brackets", "job_name": "Brackets", "company": "Test Co",
        "currency": "USD", "amount": "12050", "due": "2026-12-31",
        "_links": {
            "company": {"id": COMPANY, "name": "Test Co"},
            "currency": {"id": usd, "name": "USD"}
        },
        "lines": [
            {"company": "Other Co", "qty": 4,
             "_links": {"company": {"id": OTHER_COMPANY, "name": "Other Co"}}},
            {"company": null, "qty": 1, "_links": {"company": null}}
        ]
    }));
    assert_eq!(created.record, expected);
    let patch = body(json!({"lines": [{"company": "Test Co", "qty": 2}]}));
    let updated = records.update(&mut conn, job, (Key::Name("Brackets"), patch)).await.unwrap();
    let lines = json!([{
        "company": "Test Co", "qty": 2,
        "_links": {"company": {"id": COMPANY, "name": "Test Co"}}
    }]);
    assert_eq!(updated.record.get("lines"), Some(&lines));
    assert_eq!(updated.record.get("amount"), Some(&json!("12050")));
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM job__lines WHERE parent = $1")
        .bind(id)
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    let operations = audit_operations(&mut conn, (TENANT, "job", id)).await;
    assert_eq!(operations, ["create", "change"]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_change_of_rows_alone_moves_the_records_version_on() {
    let db = TestDb::new().await;
    let schema = schema_with_jobs();
    add_job_tables(&db, &schema).await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("jobs@example.com", &["System Manager"])).await;
    grant_system_manager(&mut conn, TENANT, "job").await;
    let records = records(schema);
    let job = scope(principal, "job");
    let mut tx = conn.begin().await.unwrap();
    // The transaction's time: the insert takes it, each update one microsecond more.
    let now: i64 = sqlx::query_scalar("SELECT (extract(epoch FROM now()) * 1000000)::bigint")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let new = body(json!({"job_name": "Brackets", "company": "Test Co", "lines": [{"qty": 1}]}));
    let created = records.create(&mut tx, job, new).await.unwrap();
    let id = created.id.unwrap();
    assert_eq!(created.version.as_str(), format!("{id}.{now}"));
    let rows = body(json!({"lines": [{"qty": 2}]}));
    let key = Key::Name("Brackets").expecting(Some(&created.version));
    let changed = records.update(&mut tx, job, (key, rows)).await.unwrap();
    assert_eq!(changed.version.as_str(), format!("{id}.{}", now.checked_add(1).unwrap()));
    let same = body(json!({"lines": [{"qty": 2}]}));
    let unchanged = records.update(&mut tx, job, (Key::Name("Brackets"), same)).await.unwrap();
    assert_eq!(unchanged.version, changed.version);
    let stale = created.version;
    let late = body(json!({"lines": [{"qty": 3}]}));
    let refused =
        records.update(&mut tx, job, (Key::Name("Brackets").expecting(Some(&stale)), late));
    assert!(matches!(refused.await, Err(RecordError::PreconditionFailed)));
    tx.commit().await.unwrap();
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_row_linking_to_an_unknown_name_is_refused_naming_the_row() {
    let db = TestDb::new().await;
    let schema = schema_with_jobs();
    add_job_tables(&db, &schema).await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("jobs@example.com", &["System Manager"])).await;
    grant_system_manager(&mut conn, TENANT, "job").await;
    let records = records(schema);
    let new = body(json!({
        "job_name": "Brackets", "company": "Test Co",
        "lines": [{"qty": 1}, {"company": "Nobody Inc", "qty": 2}]
    }));
    let refused = records.create(&mut conn, scope(principal, "job"), new).await;
    let Err(RecordError::Invalid(details)) = refused else { panic!("{refused:?}") };
    let fields: Vec<&str> = details.iter().map(|detail| detail.field.as_str()).collect();
    assert_eq!(fields, ["lines[1].company"]);
    let jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM job").fetch_one(&mut conn).await.unwrap();
    assert_eq!(jobs, 0);
    drop(conn);
    db.drop_db().await;
}
