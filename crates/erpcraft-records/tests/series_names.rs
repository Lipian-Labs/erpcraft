// SPDX-License-Identifier: AGPL-3.0-only
//! Records named by a numbering series, created through the generic create against the migrated
//! database. No platform record type is named by a series yet, so four made-up ones are added to
//! the platform schema with the migration `erpcraft_meta::alter_tables` writes:
//!
//! - `ticket`, `TKT-.#####`: a plain counter, with an optional `company` link;
//! - `day_note`, `DAY-.YYYY.MM.DD.-.###`: today's date in the tenant's time zone;
//! - `branch_order`, `ABBR.-.{branch}.-.####`: the company's abbreviation and a select field;
//! - `receipt`, `RCT-.###.-.ABBR`: the abbreviation after the number.
//!
//! Expected names are written out by hand; the date is read from the database in the create's own
//! transaction, so the test never compares with its own clock. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

#[path = "../../erpcraft-db/tests/common/mod.rs"]
mod common;
mod support;

use erpcraft_api::ErrorDetail;
use erpcraft_auth::Principal;
use erpcraft_meta::{AlterOptions, Field, FieldKind, NamingRule, RecordType, Schema, alter_tables};
use erpcraft_records::{Record, RecordError, Records, Stored};
use serde_json::json;
use sqlx::{AssertSqlSafe, Connection, PgConnection};

use common::{COMPANY, TENANT, TestDb};
use support::{add_user, body, grant_system_manager, platform, records, scope};

/// The made-up record types, each named by its series.
const SERIES_TYPES: [&str; 4] = ["ticket", "day_note", "branch_order", "receipt"];

const TICKET_SERIES: &str = "TKT-.#####";
const DAY_SERIES: &str = "DAY-.YYYY.MM.DD.-.###";
const BRANCH_SERIES: &str = "ABBR.-.{branch}.-.####";
const RECEIPT_SERIES: &str = "RCT-.###.-.ABBR";

/// The time zone the date test sets: UTC+14, so its date is often not UTC's.
const KIRITIMATI: &str = "Pacific/Kiritimati";

fn series(pattern: &str) -> NamingRule {
    NamingRule::Series { prefix: pattern.to_owned() }
}

/// The platform's record types and the three made-up ones of the header.
fn schema_with_series() -> Schema {
    let ticket = RecordType::standalone("ticket", "Ticket", series(TICKET_SERIES)).section(
        None,
        vec![
            Field::new("subject", "Subject", FieldKind::Data { max_length: 40 }).required(),
            Field::link("company", "Company", "company"),
        ],
    );
    let day_note = RecordType::standalone("day_note", "Day Note", series(DAY_SERIES))
        .section(None, vec![Field::text("note", "Note")]);
    let branch_order =
        RecordType::standalone("branch_order", "Branch Order", series(BRANCH_SERIES)).section(
            None,
            vec![
                Field::link("company", "Company", "company"),
                Field::select("branch", "Branch", &["NORTH", "SOUTH"]),
            ],
        );
    let receipt = RecordType::standalone("receipt", "Receipt", series(RECEIPT_SERIES))
        .section(None, vec![Field::link("company", "Company", "company")]);
    let mut record_types = platform().record_types().to_vec();
    record_types.extend([ticket, day_note, branch_order, receipt]);
    Schema::new(record_types).expect("the schema with series is accepted")
}

/// A migrated database with the made-up tables, an application connection, the operations, and
/// a System Manager who may create all three record types.
async fn setup() -> (TestDb, PgConnection, Records, Principal) {
    let db = TestDb::new().await;
    let schema = schema_with_series();
    let ddl = alter_tables(&platform(), &schema, &AlterOptions::new()).expect("the migration");
    let grant = "GRANT SELECT, INSERT, UPDATE, DELETE ON ticket, day_note, branch_order, receipt \
         TO erpcraft_app";
    sqlx::raw_sql(AssertSqlSafe(format!("{ddl}\n{grant};")))
        .execute(&db.pool)
        .await
        .expect("create the series tables");
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("series@example.com", &["System Manager"])).await;
    for record_type in SERIES_TYPES {
        grant_system_manager(&mut conn, TENANT, record_type).await;
    }
    (db, conn, records(schema), principal)
}

/// The name of a stored record.
fn name_of(stored: &Stored) -> &str {
    stored.record["name"].as_str().expect("a standalone record has a name")
}

/// The fields a refusal names, in its order.
fn refused_fields(result: Result<Stored, RecordError>) -> Vec<String> {
    match result {
        Err(RecordError::Invalid(details)) => {
            details.into_iter().map(|detail| detail.field).collect()
        }
        other => panic!("expected the body to be refused, got {other:?}"),
    }
}

/// How a create is refused whose `company` names a company the caller can't have: one the tenant
/// does not have, or one their user permissions refuse, alike (#45).
fn no_such_company() -> Vec<ErrorDetail> {
    vec![ErrorDetail { field: "company".to_owned(), issue: "names no `company` record".to_owned() }]
}

fn refused_details(result: Result<Stored, RecordError>) -> Vec<ErrorDetail> {
    match result {
        Err(RecordError::Invalid(details)) => details,
        other => panic!("expected the body to be refused, got {other:?}"),
    }
}

fn ticket(subject: &str) -> Record {
    body(json!({"subject": subject}))
}

/// The counters of `series` in the test tenant, as `(prefix, current)` in prefix order.
async fn counters(conn: &mut PgConnection, series: &str) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT prefix::text, current FROM numbering_series \
          WHERE tenant_id = $1 AND series = $2 ORDER BY prefix",
    )
    .bind(TENANT)
    .bind(series)
    .fetch_all(&mut *conn)
    .await
    .expect("read the counters")
}

#[tokio::test]
async fn two_creates_get_consecutive_names() {
    let (db, mut conn, records, principal) = setup().await;
    let tickets = scope(principal, "ticket");
    let first = records.create(&mut conn, tickets, ticket("First")).await.unwrap();
    let second = records.create(&mut conn, tickets, ticket("Second")).await.unwrap();
    assert_eq!((name_of(&first), name_of(&second)), ("TKT-00001", "TKT-00002"));
    assert_eq!(first.record.get("subject"), Some(&json!("First")));
    assert_eq!(counters(&mut conn, TICKET_SERIES).await, [(String::from("TKT-"), 2)]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_body_carrying_a_name_is_refused_and_takes_no_number() {
    let (db, mut conn, records, principal) = setup().await;
    let tickets = scope(principal, "ticket");
    let named = body(json!({"subject": "Named", "name": "TKT-00001"}));
    let refused = records.create(&mut conn, tickets, named).await;
    assert_eq!(refused_fields(refused), ["name"]);
    let created = records.create(&mut conn, tickets, ticket("Unnamed")).await.unwrap();
    assert_eq!(name_of(&created), "TKT-00001");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_create_refused_after_the_body_check_takes_no_number() {
    let (db, mut conn, records, principal) = setup().await;
    let tickets = scope(principal, "ticket");
    let first = records.create(&mut conn, tickets, ticket("First")).await.unwrap();
    assert_eq!(name_of(&first), "TKT-00001");
    // A link to a company the tenant does not have.
    let bad_link = body(json!({"subject": "Bad link", "company": "Nobody Inc"}));
    let refused = records.create(&mut conn, tickets, bad_link).await;
    assert_eq!(refused_details(refused), no_such_company());
    // A user who may create tickets, but whose user permission allows Test Co only.
    let limited = add_user(&mut conn, TENANT, ("limited@example.com", &["System Manager"])).await;
    sqlx::query(
        "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
         VALUES ($1, 'limited-test-co', $2, 'company', $3)",
    )
    .bind(TENANT)
    .bind(limited.user_id.0)
    .bind(COMPANY)
    .execute(&mut conn)
    .await
    .unwrap();
    let elsewhere = body(json!({"subject": "Elsewhere", "company": "Other Co"}));
    let refused = records.create(&mut conn, scope(limited, "ticket"), elsewhere).await;
    // Refused as the missing company above, so the caller can't tell Other Co exists.
    assert_eq!(refused_details(refused), no_such_company());
    let next = records.create(&mut conn, tickets, ticket("Next")).await.unwrap();
    assert_eq!(name_of(&next), "TKT-00002");
    assert_eq!(counters(&mut conn, TICKET_SERIES).await, [(String::from("TKT-"), 2)]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_rolled_back_create_gives_its_number_back() {
    let (db, mut conn, records, principal) = setup().await;
    let tickets = scope(principal, "ticket");
    let mut tx = conn.begin().await.unwrap();
    let undone = records.create(&mut tx, tickets, ticket("Undone")).await.unwrap();
    assert_eq!(name_of(&undone), "TKT-00001");
    tx.rollback().await.unwrap();
    let kept = records.create(&mut conn, tickets, ticket("Kept")).await.unwrap();
    assert_eq!(name_of(&kept), "TKT-00001");
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ticket").fetch_one(&mut conn).await.unwrap();
    assert_eq!(stored, 1);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_date_token_counts_under_today_in_the_tenant_time_zone() {
    let (db, mut conn, records, principal) = setup().await;
    sqlx::query("UPDATE tenant_settings SET time_zone = $2 WHERE tenant_id = $1")
        .bind(TENANT)
        .bind(KIRITIMATI)
        .execute(&mut conn)
        .await
        .unwrap();
    // An old day's counter, which today's names must not count on. Only the owner may write
    // counters, so the superuser's pool sets it.
    sqlx::query(
        "INSERT INTO numbering_series (tenant_id, series, prefix, current) \
         VALUES ($1, $2, $3, 41)",
    )
    .bind(TENANT)
    .bind(DAY_SERIES)
    .bind("DAY-19990101-")
    .execute(&db.pool)
    .await
    .unwrap();
    let notes = scope(principal, "day_note");
    let mut tx = conn.begin().await.unwrap();
    // `now()` is the transaction's start, so this is the date the creates below use.
    let today: String =
        sqlx::query_scalar("SELECT to_char((now() AT TIME ZONE $1)::date, 'YYYYMMDD')")
            .bind(KIRITIMATI)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    let first = records.create(&mut tx, notes, body(json!({}))).await.unwrap();
    let second = records.create(&mut tx, notes, body(json!({"note": "x"}))).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(name_of(&first), format!("DAY-{today}-001"));
    assert_eq!(name_of(&second), format!("DAY-{today}-002"));
    let expected = [(String::from("DAY-19990101-"), 41), (format!("DAY-{today}-"), 2)];
    assert_eq!(counters(&mut conn, DAY_SERIES).await, expected);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn abbr_takes_the_abbreviation_of_the_company_linked_and_needs_one() {
    let (db, mut conn, records, principal) = setup().await;
    let orders = scope(principal, "branch_order");
    let order = |company: &str| body(json!({"company": company, "branch": "NORTH"}));
    let test_co = records.create(&mut conn, orders, order("Test Co")).await.unwrap();
    let other_co = records.create(&mut conn, orders, order("Other Co")).await.unwrap();
    let again = records.create(&mut conn, orders, order("Test Co")).await.unwrap();
    // Each company's abbreviation is a prefix of its own, counted from 1.
    assert_eq!(name_of(&test_co), "TC-NORTH-0001");
    assert_eq!(name_of(&other_co), "OC-NORTH-0001");
    assert_eq!(name_of(&again), "TC-NORTH-0002");
    let no_company = body(json!({"branch": "NORTH"}));
    let refused = records.create(&mut conn, orders, no_company).await;
    assert_eq!(refused_fields(refused), ["company"]);
    let next = records.create(&mut conn, orders, order("Test Co")).await.unwrap();
    assert_eq!(name_of(&next), "TC-NORTH-0003");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_value_after_the_number_a_name_cannot_take_is_refused_before_a_number_is_taken() {
    let (db, mut conn, records, principal) = setup().await;
    // A tab: a company may have it (written past the API's body check), a name takes no control
    // character. An abbreviation too long for a name can no longer be stored at all.
    sqlx::query(
        "UPDATE company SET abbr = 'A' || chr(9) || 'B' WHERE tenant_id = $1 AND name = $2",
    )
    .bind(TENANT)
    .bind("Other Co")
    .execute(&db.pool)
    .await
    .expect("put a control character in the abbreviation");
    let receipts = scope(principal, "receipt");
    let receipt = |company: &str| body(json!({"company": company}));
    let refused = records.create(&mut conn, receipts, receipt("Other Co")).await;
    assert_eq!(refused_fields(refused), ["company"]);
    assert_eq!(counters(&mut conn, RECEIPT_SERIES).await, []);
    let first = records.create(&mut conn, receipts, receipt("Test Co")).await.unwrap();
    assert_eq!(name_of(&first), "RCT-001-TC");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_field_token_takes_the_field_value_and_needs_one() {
    let (db, mut conn, records, principal) = setup().await;
    let orders = scope(principal, "branch_order");
    let south = body(json!({"company": "Test Co", "branch": "SOUTH"}));
    let created = records.create(&mut conn, orders, south).await.unwrap();
    assert_eq!(name_of(&created), "TC-SOUTH-0001");
    let no_branch = body(json!({"company": "Test Co"}));
    let refused = records.create(&mut conn, orders, no_branch).await;
    assert_eq!(refused_fields(refused), ["branch"]);
    // Every value the series needs is reported at once.
    let refused = records.create(&mut conn, orders, body(json!({}))).await;
    assert_eq!(refused_fields(refused), ["branch", "company"]);
    drop(conn);
    db.drop_db().await;
}
