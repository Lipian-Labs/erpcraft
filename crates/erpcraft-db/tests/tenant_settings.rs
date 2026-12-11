// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres keeps tenant settings right (#73): every tenant has exactly one settings row, starting
//! at ERPCraft's defaults; bad time zones and locales are refused; the default country (#74) and
//! currency are the tenant's own; the application may read and change the settings but not add,
//! remove or move rows; and a tenant's row can only go with the tenant. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use sqlx::{AssertSqlSafe, PgConnection, Row};

use common::{
    CHECK_VIOLATION, FOREIGN_KEY_VIOLATION, INSUFFICIENT_PRIVILEGE, NOT_NULL_VIOLATION,
    OTHER_TENANT, RESTRICT_VIOLATION, TENANT, TestDb, UNIQUE_VIOLATION, add_other_tenant,
    country_row, sqlstate, usd_row,
};

/// The settings columns, in the order the tests read them.
const SETTINGS: &str = "time_zone::text, locale::text, date_format::text, time_format::text, \
                        first_day_of_the_week::text, country, default_currency";

/// ERPCraft's defaults, worked out from `TenantSettings::default` in erpcraft-core.
const DEFAULTS: (&str, &str, &str, &str, &str) =
    ("Etc/UTC", "en-US", "yyyy-mm-dd", "HH:mm:ss", "Sunday");

/// One tenant's settings row, as text, and its default country's and currency's ids.
type SettingsRow = (String, String, String, String, String, Option<i64>, Option<i64>);

async fn settings_of(conn: &mut PgConnection, tenant: i64) -> SettingsRow {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {SETTINGS} FROM tenant_settings WHERE tenant_id = $1"
    )))
    .bind(tenant)
    .fetch_one(conn)
    .await
    .expect("the tenant has a settings row")
}

async fn rows_of(db: &TestDb, tenant: i64) -> i64 {
    sqlx::query("SELECT count(*) FROM tenant_settings WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_one(&db.pool)
        .await
        .expect("count the tenant's settings rows")
        .get(0)
}

/// Sets `column` of `TENANT`'s settings to `value`, on `conn`.
async fn set(
    conn: &mut PgConnection,
    column: &'static str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(AssertSqlSafe(format!(
        "UPDATE tenant_settings SET {column} = $1 WHERE tenant_id = $2"
    )))
    .bind(value)
    .bind(TENANT)
    .execute(conn)
    .await
    .map(|_| ())
}

/// Sets the default country of `tenant` to country row `country`, on `conn`.
async fn set_country(
    conn: &mut PgConnection,
    (tenant, country): (i64, i64),
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE tenant_settings SET country = $1 WHERE tenant_id = $2")
        .bind(country)
        .bind(tenant)
        .execute(conn)
        .await
        .map(|_| ())
}

#[tokio::test]
async fn a_new_tenant_gets_one_row_at_the_defaults() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let mut conn = db.pool.acquire().await.expect("connect");
    for tenant in [TENANT, OTHER_TENANT] {
        assert_eq!(rows_of(&db, tenant).await, 1, "tenant {tenant}");
        let (time_zone, locale, date_format, time_format, first_day, country, currency) =
            settings_of(&mut conn, tenant).await;
        assert_eq!((&*time_zone, &*locale, &*date_format, &*time_format, &*first_day), DEFAULTS);
        assert_eq!((country, currency), (None, None), "no country and no currency yet");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_second_row_for_a_tenant_is_refused() {
    let db = TestDb::new().await;
    let err = sqlx::query("INSERT INTO tenant_settings (tenant_id) VALUES ($1)")
        .bind(TENANT)
        .execute(&db.pool)
        .await
        .expect_err("the tenant already has its row");
    assert_eq!(sqlstate(&err).as_deref(), Some(UNIQUE_VIOLATION), "{err}");
    assert_eq!(rows_of(&db, TENANT).await, 1);
    db.drop_db().await;
}

#[tokio::test]
async fn good_values_are_kept() {
    let db = TestDb::new().await;
    let mut conn = db.pool.acquire().await.expect("connect");
    for (column, value) in [
        ("time_zone", "America/Chicago"),
        ("locale", "zh-Hant-TW"),
        ("locale", "es-419"),
        ("date_format", "dd.mm.yyyy"),
        ("time_format", "HH:mm"),
        ("first_day_of_the_week", "Monday"),
    ] {
        set(&mut conn, column, value).await.unwrap_or_else(|err| panic!("{column} {value}: {err}"));
    }
    let germany = country_row(&db.pool, TENANT, "DE").await;
    set_country(&mut conn, (TENANT, germany)).await.expect("the tenant's own Germany");
    let (time_zone, locale, _, _, first_day, country, _) = settings_of(&mut conn, TENANT).await;
    assert_eq!((&*time_zone, &*locale, &*first_day), ("America/Chicago", "es-419", "Monday"));
    assert_eq!(country, Some(germany));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn bad_time_zones_locales_and_formats_are_refused() {
    let db = TestDb::new().await;
    let mut conn = db.pool.acquire().await.expect("connect");
    let bad = [
        ("time_zone", "Mars/Olympus_Mons"),
        ("time_zone", "america/chicago"),
        ("time_zone", ""),
        ("locale", "en_US"),
        ("locale", "en-us"),
        ("locale", "EN-US"),
        ("locale", "zh-hant-TW"),
        ("locale", "english"),
        ("locale", "en-US-u-nu-latn"),
        ("locale", ""),
        ("date_format", "yy-mm-dd"),
        ("time_format", "hh:mm"),
        ("first_day_of_the_week", "Funday"),
    ];
    for (column, value) in bad {
        let err = set(&mut conn, column, value).await.expect_err("refused");
        assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{column} {value:?}: {err}");
    }
    let err = sqlx::query("UPDATE tenant_settings SET time_zone = NULL WHERE tenant_id = $1")
        .bind(TENANT)
        .execute(&mut *conn)
        .await
        .expect_err("a time zone is required");
    assert_eq!(sqlstate(&err).as_deref(), Some(NOT_NULL_VIOLATION), "{err}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_default_currency_must_be_one_of_the_tenants_own() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let own = usd_row(&db.pool, OTHER_TENANT).await;
    let theirs = usd_row(&db.pool, TENANT).await;
    let set_currency = |currency: i64| {
        sqlx::query("UPDATE tenant_settings SET default_currency = $1 WHERE tenant_id = $2")
            .bind(currency)
            .bind(OTHER_TENANT)
            .execute(&db.pool)
    };
    let err = set_currency(theirs).await.expect_err("a link can't reach another tenant");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    set_currency(own).await.expect("the tenant's own dollar");
    db.drop_db().await;
}

#[tokio::test]
async fn the_default_country_must_be_one_of_the_tenants_own() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let own = country_row(&db.pool, OTHER_TENANT, "DE").await;
    let theirs = country_row(&db.pool, TENANT, "DE").await;
    let mut conn = db.pool.acquire().await.expect("connect");
    let err = set_country(&mut conn, (OTHER_TENANT, theirs))
        .await
        .expect_err("a link can't reach another tenant");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    set_country(&mut conn, (OTHER_TENANT, own)).await.expect("the tenant's own Germany");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn application_may_read_and_change_the_settings_columns_only() {
    let db = TestDb::new().await;
    let usd = usd_row(&db.pool, TENANT).await;
    let germany = country_row(&db.pool, TENANT, "DE").await;
    let mut conn = db.connect_as_app().await;
    settings_of(&mut conn, TENANT).await;
    sqlx::query(
        "UPDATE tenant_settings \
            SET time_zone = 'Europe/Berlin', locale = 'de-DE', date_format = 'dd.mm.yyyy', \
                time_format = 'HH:mm', first_day_of_the_week = 'Monday', country = $1, \
                default_currency = $2, modified_at = now() \
          WHERE tenant_id = $3",
    )
    .bind(germany)
    .bind(usd)
    .bind(TENANT)
    .execute(&mut conn)
    .await
    .expect("the application may change every setting");
    let err = set(&mut conn, "time_zone", "Nowhere/Land").await.expect_err("unknown zone");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "the trigger holds for the app");
    for sql in [
        "INSERT INTO tenant_settings (tenant_id) VALUES (1)",
        "DELETE FROM tenant_settings WHERE tenant_id = 1",
        "UPDATE tenant_settings SET tenant_id = 2 WHERE tenant_id = 1",
        "UPDATE tenant_settings SET created_at = now() WHERE tenant_id = 1",
    ] {
        let err = sqlx::query(sql).execute(&mut conn).await.expect_err(sql);
        assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{sql}: {err}");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_tenants_row_cannot_be_deleted_while_the_tenant_exists() {
    let db = TestDb::new().await;
    // The guard is deferred to commit: a statement on its own commits at once, so it fails here.
    let err = sqlx::query("DELETE FROM tenant_settings WHERE tenant_id = $1")
        .bind(TENANT)
        .execute(&db.pool)
        .await
        .expect_err("the tenant still exists");
    assert_eq!(sqlstate(&err).as_deref(), Some(RESTRICT_VIOLATION), "{err}");
    assert_eq!(rows_of(&db, TENANT).await, 1);
    db.drop_db().await;
}

#[tokio::test]
async fn a_tenants_row_can_be_replaced_within_one_transaction() {
    let db = TestDb::new().await;
    let mut tx = db.pool.begin().await.expect("begin");
    for sql in [
        "DELETE FROM tenant_settings WHERE tenant_id = 1",
        "INSERT INTO tenant_settings (tenant_id, time_zone) VALUES (1, 'Asia/Tokyo')",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.expect(sql);
    }
    tx.commit().await.expect("the tenant has a row again at commit");
    let mut conn = db.pool.acquire().await.expect("connect");
    assert_eq!(settings_of(&mut conn, TENANT).await.0, "Asia/Tokyo");
    drop(conn);
    db.drop_db().await;
}
