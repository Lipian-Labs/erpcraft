// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres keeps currencies right (#59): every tenant has the ISO 4217 currencies that hold
//! amounts, postings may only name one their tenant has, and the application can't change what
//! ISO fixes. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use sqlx::Row;

use common::{
    CHECK_VIOLATION, FOREIGN_KEY_VIOLATION, INSUFFICIENT_PRIVILEGE, TENANT, TestDb, USD, post,
    sqlstate,
};

/// ISO 4217 List One's currencies with minor units, as the ledger kernel's table holds them.
const ISO_WITH_MINOR_UNITS: i64 = 165;
/// XXX, "no currency": an ISO code with no minor units, so no tenant has it.
const NO_CURRENCY: i16 = 999;

/// A balanced two-line journal in `currency`.
async fn post_in(db: &TestDb, currency: i16) -> Result<i64, sqlx::Error> {
    post(&db.pool, &[(1, currency, "100"), (2, currency, "-100")]).await
}

#[tokio::test]
async fn every_tenant_has_the_iso_currencies_that_hold_amounts() {
    let db = TestDb::new().await;
    let row = sqlx::query(
        "SELECT count(*), \
                count(*) FILTER (WHERE code = 'USD' AND numeric_code = 840 AND minor_units = 2), \
                count(*) FILTER (WHERE code = 'JPY' AND minor_units = 0), \
                count(*) FILTER (WHERE code = 'XAU'), \
                bool_and(enabled) \
           FROM currency WHERE tenant_id = $1",
    )
    .bind(TENANT)
    .fetch_one(&db.pool)
    .await
    .expect("count the tenant's currencies");
    assert_eq!(row.get::<i64, _>(0), ISO_WITH_MINOR_UNITS);
    assert_eq!((row.get::<i64, _>(1), row.get::<i64, _>(2)), (1, 1));
    assert_eq!(row.get::<i64, _>(3), 0, "gold holds no amount");
    assert!(row.get::<bool, _>(4), "every currency starts enabled");
    db.drop_db().await;
}

#[tokio::test]
async fn posting_in_a_currency_the_tenant_lacks_is_refused() {
    let db = TestDb::new().await;
    let err = post_in(&db, NO_CURRENCY).await.expect_err("no tenant has XXX");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    post_in(&db, USD).await.expect("the tenant has the US dollar");
    db.drop_db().await;
}

#[tokio::test]
async fn currency_codes_outside_iso_range_are_refused() {
    let db = TestDb::new().await;
    for code in [0, 1_000, i16::MIN, i16::MAX] {
        let err = post_in(&db, code).await.expect_err("ISO numeric codes are 1 to 999");
        assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{code}: {err}");
    }
    db.drop_db().await;
}

#[tokio::test]
async fn application_may_rename_and_disable_but_not_change_iso_facts() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    sqlx::query("UPDATE currency SET symbol = 'US$', enabled = false WHERE code = 'USD'")
        .execute(&mut conn)
        .await
        .expect("the application may set a symbol and disable a currency");
    for sql in [
        "UPDATE currency SET minor_units = 3 WHERE code = 'USD'",
        "UPDATE currency SET numeric_code = 841 WHERE code = 'USD'",
        "DELETE FROM currency WHERE code = 'EUR'",
        "INSERT INTO currency (tenant_id, name, code, numeric_code, currency_name, minor_units) \
         VALUES (1, 'ZZZ', 'ZZZ', 1, 'Made up', 2)",
        "INSERT INTO iso_currencies VALUES (1, 'ZZZ', 'Made up', 2)",
    ] {
        let err = sqlx::query(sql).execute(&mut conn).await.expect_err(sql);
        assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{sql}: {err}");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_currency_with_postings_cannot_be_deleted() {
    let db = TestDb::new().await;
    post_in(&db, common::EUR).await.expect("a journal in euros");
    let err = sqlx::query("DELETE FROM currency WHERE tenant_id = $1 AND code = 'EUR'")
        .bind(TENANT)
        .execute(&db.pool)
        .await
        .expect_err("the postings reference it");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    db.drop_db().await;
}

/// The migration before the currencies one, when the application could still insert currencies.
const BEFORE_CURRENCIES: i64 = 20_261_211_090_000;

/// A tenant with one currency row of its own making, as #58 allowed.
macro_rules! tenant_with_currency {
    ($name:literal, $code:literal, $numeric:literal, $minor_units:literal) => {
        concat!(
            "INSERT INTO tenants (name) VALUES ('Earlier tenant'); ",
            "INSERT INTO currency (tenant_id, name, code, numeric_code, currency_name, minor_units) ",
            "SELECT id, '", $name, "', '", $code, "', ", $numeric, ", 'Made by hand', ",
            $minor_units, " FROM tenants"
        )
    };
}

#[tokio::test]
async fn a_currency_row_that_is_not_isos_stops_the_migration() {
    for (what, rows) in [
        ("minor units that differ from ISO's", tenant_with_currency!("USD", "USD", 840, 3)),
        ("another currency's code as its name", tenant_with_currency!("USD", "EUR", 978, 2)),
        ("a code that is not its number's", tenant_with_currency!("ZZZ", "ZZZ", 840, 2)),
        ("a number ISO gives no minor units", tenant_with_currency!("XAU", "XAU", 959, 0)),
    ] {
        let (db, rest) = TestDb::migrated_over(BEFORE_CURRENCIES, rows).await;
        let error = rest.expect_err(what);
        assert!(error.contains("is not the ISO 4217 currency it claims to be"), "{what}: {error}");
        db.drop_db().await;
    }
}

#[tokio::test]
async fn an_iso_currency_made_earlier_is_kept_and_the_rest_are_added() {
    let rows = tenant_with_currency!("Dollar", "USD", 840, 2);
    let (db, rest) = TestDb::migrated_over(BEFORE_CURRENCIES, rows).await;
    assert_eq!(rest, Ok(()));
    let row = sqlx::query(
        "SELECT count(*), count(*) FILTER (WHERE numeric_code = 840), \
                count(*) FILTER (WHERE name = 'Dollar' AND currency_name = 'Made by hand') \
           FROM currency",
    )
    .fetch_one(&db.pool)
    .await
    .expect("count the tenant's currencies");
    assert_eq!(row.get::<i64, _>(0), ISO_WITH_MINOR_UNITS);
    assert_eq!((row.get::<i64, _>(1), row.get::<i64, _>(2)), (1, 1), "the row is kept as it was");
    db.drop_db().await;
}
