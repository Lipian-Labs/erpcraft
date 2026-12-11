// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres keeps countries right (#74): every tenant has the ISO 3166-1 countries, exactly
//! erpcraft-core's `COUNTRIES`; the application can't change their codes; a company's country is
//! one of its tenant's own; and the migration turns the codes companies and tenant settings held
//! into links, or stops on a code no country has. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use sqlx::{PgPool, Row};

use common::{
    FOREIGN_KEY_VIOLATION, INSUFFICIENT_PRIVILEGE, OTHER_TENANT, TENANT, TestDb, add_other_tenant,
    country_row, sqlstate, usd_row,
};
use erpcraft_core::countries::COUNTRIES;

/// How many alpha-2 codes ISO 3166-1 officially assigns.
const ISO_3166_ASSIGNED: i64 = 249;

/// An id no country of the seeded data has.
const MISSING: i64 = 999_999;

/// The migration before the countries one, when a country was a two-letter code.
const BEFORE_COUNTRIES: i64 = 20_261_212_090_000;

/// What the migration says of a stored code no country has.
const NO_SUCH_COUNTRY: &str = "is not the ISO 3166-1 alpha-2 code of any country";

/// `(code, name)` of every row `sql` returns, in its order.
async fn code_name_rows(pool: &PgPool, sql: &'static str) -> Vec<(String, String)> {
    sqlx::query_as(sql).fetch_all(pool).await.expect("read the countries")
}

/// erpcraft-core's ISO 3166-1 table, as `(code, name)`.
fn rust_rows() -> Vec<(String, String)> {
    COUNTRIES.iter().map(|country| (country.alpha_2.to_owned(), country.name.to_owned())).collect()
}

/// Inserts a company of `tenant` in country row `country`, paying in `tenant`'s US dollar.
async fn insert_company(db: &TestDb, tenant: i64, country: i64) -> Result<(), sqlx::Error> {
    let usd = usd_row(&db.pool, tenant).await;
    sqlx::query(
        "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
         VALUES ($1, 'Abroad Co', 'Abroad Co', 'AB', $2, $3)",
    )
    .bind(tenant)
    .bind(country)
    .bind(usd)
    .execute(&db.pool)
    .await
    .map(|_| ())
}

#[tokio::test]
async fn the_iso_table_holds_exactly_erpcraft_cores_countries() {
    let db = TestDb::new().await;
    let sql = "SELECT code::text, country_name::text FROM iso_countries ORDER BY code";
    assert_eq!(code_name_rows(&db.pool, sql).await, rust_rows());
    db.drop_db().await;
}

#[tokio::test]
async fn every_tenant_old_and_new_has_the_iso_countries() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    for tenant in [TENANT, OTHER_TENANT] {
        let row = sqlx::query(
            "SELECT count(*), count(*) FILTER (WHERE name = country_name), \
                    count(*) FILTER (WHERE date_format IS NULL AND time_format IS NULL) \
               FROM country WHERE tenant_id = $1",
        )
        .bind(tenant)
        .fetch_one(&db.pool)
        .await
        .expect("count the tenant's countries");
        let counts: (i64, i64, i64) = (row.get(0), row.get(1), row.get(2));
        let all = ISO_3166_ASSIGNED;
        assert_eq!(counts, (all, all, all), "tenant {tenant}: named by ISO, no formats yet");
    }
    let sql = "SELECT code::text, name::text FROM country WHERE tenant_id = 2 ORDER BY code";
    assert_eq!(code_name_rows(&db.pool, sql).await, rust_rows(), "a new tenant's countries");
    db.drop_db().await;
}

#[tokio::test]
async fn application_may_rename_a_country_but_not_change_its_code() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    sqlx::query(
        "UPDATE country SET name = 'United States', country_name = 'United States', \
                date_format = 'mm/dd/yyyy', time_format = 'HH:mm', modified_at = now() \
          WHERE tenant_id = 1 AND code = 'US'",
    )
    .execute(&mut conn)
    .await
    .expect("the application may rename a country and set its formats");
    for sql in [
        "UPDATE country SET code = 'ZZ' WHERE tenant_id = 1 AND code = 'US'",
        "UPDATE country SET tenant_id = 2 WHERE tenant_id = 1 AND code = 'US'",
        "DELETE FROM country WHERE tenant_id = 1 AND code = 'FR'",
        "INSERT INTO country (tenant_id, name, country_name, code) \
         VALUES (1, 'Kosovo', 'Kosovo', 'XK')",
        "INSERT INTO iso_countries VALUES ('XK', 'Kosovo')",
    ] {
        let err = sqlx::query(sql).execute(&mut conn).await.expect_err(sql);
        assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{sql}: {err}");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_company_cannot_be_in_another_tenants_country_or_none() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let theirs = country_row(&db.pool, TENANT, "DE").await;
    for country in [theirs, MISSING] {
        let err = insert_company(&db, OTHER_TENANT, country).await.expect_err("not its country");
        assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{country}: {err}");
    }
    let own = country_row(&db.pool, OTHER_TENANT, "DE").await;
    insert_company(&db, OTHER_TENANT, own).await.expect("the tenant's own Germany");
    db.drop_db().await;
}

/// A tenant made before countries, with a company in country `$company` and default country
/// `$settings` (SQL: a quoted code or NULL), as #58 and #73 stored them.
macro_rules! earlier_tenant {
    ($company:literal, $settings:literal) => {
        concat!(
            "INSERT INTO tenants (name) VALUES ('Earlier tenant'); ",
            "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) ",
            "SELECT c.tenant_id, 'Earlier Co', 'Earlier Co', 'EC', '",
            $company,
            "', c.id ",
            "FROM currency AS c WHERE c.code = 'EUR'; ",
            "UPDATE tenant_settings SET country = ",
            $settings
        )
    };
}

#[tokio::test]
async fn the_migration_turns_stored_codes_into_the_tenants_countries() {
    let (db, rest) = TestDb::migrated_over(BEFORE_COUNTRIES, earlier_tenant!("DE", "'FR'")).await;
    assert_eq!(rest, Ok(()));
    let row = sqlx::query(
        "SELECT (SELECT k.code::text FROM company AS co \
                   JOIN country AS k ON k.tenant_id = co.tenant_id AND k.id = co.country), \
                (SELECT k.code::text FROM tenant_settings AS s \
                   JOIN country AS k ON k.tenant_id = s.tenant_id AND k.id = s.country)",
    )
    .fetch_one(&db.pool)
    .await
    .expect("read the links");
    let codes: (Option<String>, Option<String>) = (row.get(0), row.get(1));
    assert_eq!(codes, (Some("DE".to_owned()), Some("FR".to_owned())));
    db.drop_db().await;
}

#[tokio::test]
async fn the_migration_keeps_an_unset_default_country_unset() {
    let (db, rest) = TestDb::migrated_over(BEFORE_COUNTRIES, earlier_tenant!("DE", "NULL")).await;
    assert_eq!(rest, Ok(()));
    let unset: i64 = sqlx::query("SELECT count(*) FROM tenant_settings WHERE country IS NULL")
        .fetch_one(&db.pool)
        .await
        .expect("count the unset countries")
        .get(0);
    assert_eq!(unset, 1);
    db.drop_db().await;
}

#[tokio::test]
async fn a_stored_code_no_country_has_stops_the_migration() {
    for (what, rows, says) in [
        ("a company in Kosovo's user-assigned code", earlier_tenant!("XK", "NULL"), "company"),
        ("a company in a made-up code", earlier_tenant!("XX", "'FR'"), "company"),
        ("a made-up default country", earlier_tenant!("DE", "'XX'"), "default country"),
    ] {
        let (db, rest) = TestDb::migrated_over(BEFORE_COUNTRIES, rows).await;
        let error = rest.expect_err(what);
        assert!(error.contains(NO_SUCH_COUNTRY), "{what}: {error}");
        assert!(error.contains(says), "{what}: {error}");
        db.drop_db().await;
    }
}
