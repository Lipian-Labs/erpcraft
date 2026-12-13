// SPDX-License-Identifier: AGPL-3.0-only
//! A record's version (#72) against the migrated database, through the application role: it is
//! the record's id and `modified_at` in microseconds (`<id>.<micros>`; a single record type's
//! `<micros>` alone), so a version names one record even when another took its name at the
//! same instant; it moves on with every update (by exactly one microsecond when
//! two changes share a transaction, whose `now()` stands still), a write that changes nothing
//! leaves it, and a replace, update or delete that expects another version is refused with
//! `PreconditionFailed` and changes nothing, while a record the caller may not write is refused
//! as before, whatever version is expected. Built only with `--features postgres-tests`.
//!
//! Expected versions come from the database (`now()` of the test's own transaction, the stored
//! `modified_at`) and from the update rule worked by hand, never from the crate's own answers.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

#[path = "../../erpcraft-db/tests/common/mod.rs"]
mod common;
mod support;

use erpcraft_core::permissions::Refusal;
use erpcraft_records::{Key, RecordError, RecordVersion, Stored};
use serde_json::json;
use sqlx::{Connection, PgConnection};

use common::{COMPANY, OTHER_COMPANY, TENANT, TestDb};
use support::{add_user, body, platform, records, scope};

/// Microseconds since the epoch of `now()` on `conn`: the transaction's time inside one.
async fn now_micros(conn: &mut PgConnection) -> i64 {
    sqlx::query_scalar("SELECT (extract(epoch FROM now()) * 1000000)::bigint")
        .fetch_one(conn)
        .await
        .unwrap()
}

/// Company `id`'s stored `modified_at` in microseconds since the epoch.
async fn company_micros(conn: &mut PgConnection, id: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT (extract(epoch FROM modified_at) * 1000000)::bigint FROM company \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(TENANT)
    .bind(id)
    .fetch_one(conn)
    .await
    .unwrap()
}

/// The version of standalone record `id` whose row's `modified_at` is `micros`.
fn version(id: i64, micros: i64) -> RecordVersion {
    RecordVersion::new(&format!("{id}.{micros}")).unwrap()
}

/// The version of a single record type's row whose `modified_at` is `micros`.
fn single_version(micros: i64) -> RecordVersion {
    RecordVersion::new(&micros.to_string()).unwrap()
}

/// A version no record has.
fn stale() -> RecordVersion {
    RecordVersion::new("1").unwrap()
}

fn tax_id(stored: &Stored) -> Option<&str> {
    stored.record.get("tax_id").and_then(|value| value.as_str())
}

#[tokio::test]
async fn the_version_is_modified_at_and_moves_on_by_a_microsecond_within_a_transaction() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("m@example.com", &["System Manager"])).await;
    let records = records(platform());
    let company = scope(principal, "company");
    let read = records.read(&mut conn, company, Key::Id(COMPANY)).await.unwrap();
    assert_eq!(read.version, version(COMPANY, company_micros(&mut conn, COMPANY).await));
    let mut tx = conn.begin().await.unwrap();
    let now = now_micros(&mut tx).await;
    let first = body(json!({"tax_id": "X-1"}));
    let one = records.update(&mut tx, company, (Key::Id(COMPANY), first)).await.unwrap();
    let second = body(json!({"tax_id": "X-2"}));
    let two = records.update(&mut tx, company, (Key::Id(COMPANY), second)).await.unwrap();
    // The seeded row was written before this transaction began, so the first update takes the
    // transaction's time (later than the old value plus one microsecond) and the second, at the
    // same `now()`, the first's value plus one microsecond.
    assert_eq!(one.version, version(COMPANY, now));
    assert_eq!(two.version, version(COMPANY, now.checked_add(1).unwrap()));
    // A change of nothing writes nothing: the version stays.
    let same = body(json!({"tax_id": "X-2"}));
    let three = records.update(&mut tx, company, (Key::Id(COMPANY), same)).await.unwrap();
    assert_eq!(three.version, two.version);
    tx.commit().await.unwrap();
    assert_eq!(company_micros(&mut conn, COMPANY).await, now.checked_add(1).unwrap());
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_create_and_its_changes_in_one_transaction_never_share_a_version() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("m@example.com", &["System Manager"])).await;
    let records = records(platform());
    let company = scope(principal, "company");
    let mut tx = conn.begin().await.unwrap();
    let now = now_micros(&mut tx).await;
    let new = body(json!({
        "company_name": "Lipian Labs", "abbr": "LL", "country": support::UNITED_STATES,
        "default_currency": "USD"
    }));
    let created = records.create(&mut tx, company, new).await.unwrap();
    let id = created.id.unwrap();
    // The insert takes `now()`; each update in the same transaction one microsecond more.
    assert_eq!(created.version, version(id, now));
    let key = Key::Name("Lipian Labs").expecting(Some(&created.version));
    let patch = body(json!({"tax_id": "X-1"}));
    let patched = records.update(&mut tx, company, (key, patch)).await.unwrap();
    assert_eq!(patched.version, version(id, now.checked_add(1).unwrap()));
    // A rename is the same update of the row.
    let mut whole = created.record.clone();
    whole.remove("id");
    whole.remove("name");
    whole.insert("company_name".to_owned(), json!("Lipian Labs Ltd"));
    let key = Key::Name("Lipian Labs").expecting(Some(&patched.version));
    let replaced = records.replace(&mut tx, company, (key, whole)).await.unwrap();
    assert_eq!(replaced.version, version(id, now.checked_add(2).unwrap()));
    assert_eq!(replaced.record.get("name"), Some(&json!("Lipian Labs Ltd")));
    tx.commit().await.unwrap();
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_stale_version_is_refused_and_changes_nothing() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("m@example.com", &["System Manager"])).await;
    let records = records(platform());
    let company = scope(principal, "company");
    let before = company_micros(&mut conn, COMPANY).await;
    let stale = stale();
    let key = Key::Name("Test Co").expecting(Some(&stale));
    let patch = body(json!({"tax_id": "X-1"}));
    let refused = records.update(&mut conn, company, (key, patch)).await;
    assert!(matches!(refused, Err(RecordError::PreconditionFailed)), "{refused:?}");
    // Checked before the body: a body that would be refused is not looked at.
    let key = Key::Id(COMPANY).expecting(Some(&stale));
    let bad = body(json!({"colour": "red"}));
    let refused = records.update(&mut conn, company, (key, bad)).await;
    assert!(matches!(refused, Err(RecordError::PreconditionFailed)), "{refused:?}");
    let refused =
        records.delete(&mut conn, company, Key::Id(OTHER_COMPANY).expecting(Some(&stale)));
    assert!(matches!(refused.await, Err(RecordError::PreconditionFailed)));
    let read = records.read(&mut conn, company, Key::Id(COMPANY)).await.unwrap();
    assert_eq!(tax_id(&read), None);
    assert_eq!(company_micros(&mut conn, COMPANY).await, before);
    assert!(records.read(&mut conn, company, Key::Id(OTHER_COMPANY)).await.is_ok());
    // The current version goes through.
    let current = version(COMPANY, before);
    let key = Key::Id(COMPANY).expecting(Some(&current));
    let patch = body(json!({"tax_id": "X-1"}));
    let updated = records.update(&mut conn, company, (key, patch)).await.unwrap();
    assert_eq!(tax_id(&updated), Some("X-1"));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_delete_with_the_current_version_deletes() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("m@example.com", &["System Manager"])).await;
    let records = records(platform());
    let company = scope(principal, "company");
    let new = body(json!({
        "company_name": "Brief Ltd", "abbr": "BL", "country": support::UNITED_STATES,
        "default_currency": "USD"
    }));
    let created = records.create(&mut conn, company, new).await.unwrap();
    let id = created.id.unwrap();
    let current = version(id, company_micros(&mut conn, id).await);
    records.delete(&mut conn, company, Key::Id(id).expecting(Some(&current))).await.unwrap();
    let gone = records.read(&mut conn, company, Key::Id(id)).await;
    assert!(matches!(gone, Err(RecordError::NotFound)), "{gone:?}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_single_record_has_a_version_and_refuses_a_stale_one() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("m@example.com", &["System Manager"])).await;
    let records = records(platform());
    let settings = scope(principal, "tenant_settings");
    let read = records.read(&mut conn, settings, Key::Single).await.unwrap();
    let stored: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM modified_at) * 1000000)::bigint FROM tenant_settings \
          WHERE tenant_id = $1",
    )
    .bind(TENANT)
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(read.version, single_version(stored));
    let patch = || body(json!({"time_zone": "Europe/Madrid"}));
    let stale = stale();
    let refused =
        records.update(&mut conn, settings, (Key::Single.expecting(Some(&stale)), patch()));
    assert!(matches!(refused.await, Err(RecordError::PreconditionFailed)));
    let key = Key::Single.expecting(Some(&read.version));
    let updated = records.update(&mut conn, settings, (key, patch())).await.unwrap();
    assert_eq!(updated.record.get("time_zone"), Some(&json!("Europe/Madrid")));
    assert_ne!(updated.version, read.version);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_record_the_caller_may_not_write_is_refused_before_its_version_is_compared() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let records = records(platform());
    let reader = add_user(&mut conn, TENANT, ("reader@example.com", &["Accounts User"])).await;
    let company = scope(reader, "company");
    let stale = stale();
    let key = Key::Id(COMPANY).expecting(Some(&stale));
    let changed = records.update(&mut conn, company, (key, body(json!({"tax_id": "X"})))).await;
    assert!(matches!(changed, Err(RecordError::Refused(Refusal::NoRule))), "{changed:?}");
    let deleted = records.delete(&mut conn, company, Key::Id(COMPANY).expecting(Some(&stale)));
    assert!(matches!(deleted.await, Err(RecordError::Refused(_))));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_version_of_a_record_renamed_away_does_not_pass_for_the_one_that_took_its_name() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let principal = add_user(&mut conn, TENANT, ("m@example.com", &["System Manager"])).await;
    let records = records(platform());
    let company = scope(principal, "company");
    let alpha = |abbr: &str| {
        body(json!({
            "company_name": "Alpha Co", "abbr": abbr, "country": support::UNITED_STATES,
            "default_currency": "USD"
        }))
    };
    let a = records.create(&mut conn, company, alpha("AC")).await.unwrap();
    let a_id = a.id.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let now = now_micros(&mut tx).await;
    // A is renamed away and B created under A's old name, both at the transaction's `now()`.
    let mut renamed = a.record.clone();
    renamed.remove("id");
    renamed.remove("name");
    renamed.insert("company_name".to_owned(), json!("Alpha Old"));
    let a_now = records.replace(&mut tx, company, (Key::Id(a_id), renamed)).await.unwrap();
    let b = records.create(&mut tx, company, alpha("A2")).await.unwrap();
    let b_id = b.id.unwrap();
    assert_eq!(a_now.version, version(a_id, now));
    assert_eq!(b.version, version(b_id, now));
    // A write by that name expecting A's version reaches B, and B has another version.
    let key = Key::Name("Alpha Co").expecting(Some(&a_now.version));
    let patch = body(json!({"tax_id": "X-1"}));
    let refused = records.update(&mut tx, company, (key, patch)).await;
    assert!(matches!(refused, Err(RecordError::PreconditionFailed)), "{refused:?}");
    let refused =
        records.delete(&mut tx, company, Key::Name("Alpha Co").expecting(Some(&a_now.version)));
    assert!(matches!(refused.await, Err(RecordError::PreconditionFailed)));
    let read = records.read(&mut tx, company, Key::Id(b_id)).await.unwrap();
    assert_eq!(tax_id(&read), None);
    assert_eq!(read.version, b.version);
    tx.commit().await.unwrap();
    drop(conn);
    db.drop_db().await;
}
