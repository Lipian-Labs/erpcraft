// SPDX-License-Identifier: AGPL-3.0-only
//! Child rows and the field kinds the platform's own record types do not use, against the
//! migrated database: a made-up `job` record type (named by a field, with money, a date, a link
//! and a table of rows that link too) is added to the platform schema with the migration
//! `erpcraft_meta::alter_tables` writes, and the generic operations create, change and read it.
//! Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

#[path = "../../erpcraft-db/tests/common/mod.rs"]
mod common;
mod support;

use erpcraft_meta::{AlterOptions, Field, NamingRule, RecordType, Schema, alter_tables};
use erpcraft_records::{Key, RecordError};
use serde_json::json;
use sqlx::AssertSqlSafe;

use common::{TENANT, TestDb};
use support::{add_user, audit_operations, body, grant_system_manager, platform, records, scope};

/// The platform's record types and the made-up `job` with its `job_line` rows.
fn schema_with_jobs() -> Schema {
    let line = RecordType::child("job_line", "Job Line").section(
        None,
        vec![Field::link("company", "Company", "company"), Field::int("qty", "Qty").required()],
    );
    let job =
        RecordType::standalone("job", "Job", NamingRule::Field { field: "job_name".to_owned() })
            .section(
                None,
                vec![
                    Field::data("job_name", "Job Name").required().unique(),
                    Field::link("company", "Company", "company").required(),
                    Field::link("currency", "Currency", "currency"),
                    Field::currency("amount", "Amount", "currency"),
                    Field::date("due", "Due"),
                    Field::table("lines", "Lines", "job_line"),
                ],
            );
    let mut record_types = platform().record_types().to_vec();
    record_types.extend([line, job]);
    Schema::new(record_types).expect("the schema with jobs is accepted")
}

/// Adds the job tables to the test database, as a migration would, and lets the application
/// role use them.
async fn add_job_tables(db: &TestDb, schema: &Schema) {
    let ddl = alter_tables(&platform(), schema, &AlterOptions::new()).expect("the migration");
    let grant = "GRANT SELECT, INSERT, UPDATE, DELETE ON job, job__lines TO erpcraft_app";
    sqlx::raw_sql(AssertSqlSafe(format!("{ddl}\n{grant};")))
        .execute(&db.pool)
        .await
        .expect("create the job tables");
}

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
    let expected = body(json!({
        "id": FIRST_JOB, "name": "Brackets", "job_name": "Brackets", "company": "Test Co",
        "currency": "USD", "amount": "12050", "due": "2026-12-31",
        "lines": [{"company": "Other Co", "qty": 4}, {"company": null, "qty": 1}]
    }));
    assert_eq!(created.record, expected);
    let patch = body(json!({"lines": [{"company": "Test Co", "qty": 2}]}));
    let updated = records.update(&mut conn, job, (Key::Name("Brackets"), patch)).await.unwrap();
    assert_eq!(updated.record.get("lines"), Some(&json!([{"company": "Test Co", "qty": 2}])));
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
