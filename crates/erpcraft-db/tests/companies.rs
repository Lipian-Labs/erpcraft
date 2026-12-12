// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres keeps tenants, companies and the ledger's keys to them right (#58): every record and
//! every journal belongs to a tenant and company that exist, links never cross tenants, and a
//! renamed company keeps its journals. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use sqlx::{PgConnection, Row};

use common::{
    CHECK_VIOLATION, COMPANY, FOREIGN_KEY_VIOLATION, INSUFFICIENT_PRIVILEGE, OTHER_TENANT, TENANT,
    TestDb, UNIQUE_VIOLATION, USD, add_other_tenant, country_row, insert_journal, post, sqlstate,
    usd_row,
};

/// An id no tenant or company of the seeded data has.
const MISSING: i64 = 999;

/// Postgres's `string_data_right_truncation`: a value longer than its `VARCHAR`.
const STRING_TOO_LONG: &str = "22001";

/// The migration before the one that bounds abbreviations to ten characters.
const BEFORE_ABBR_BOUND: i64 = 20_261_219_090_000;

/// What that migration says when two companies have a longer abbreviation.
const TWO_TOO_LONG: &str = "2 companies have an abbreviation longer than 10 characters";

/// Inserts a company `name` (abbreviation `abbr`) into `tenant`, paying in currency row `currency`
/// and in country row `country`.
async fn insert_company(
    conn: &mut PgConnection,
    (tenant, name, abbr): (i64, &str, &str),
    (currency, country): (i64, i64),
) -> Result<i64, sqlx::Error> {
    Ok(sqlx::query(
        "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
         VALUES ($1, $2, $2, $3, $4, $5) RETURNING id",
    )
    .bind(tenant)
    .bind(name)
    .bind(abbr)
    .bind(country)
    .bind(currency)
    .fetch_one(conn)
    .await?
    .get(0))
}

async fn insert_journal_for(db: &TestDb, tenant: i64, company: i64) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO ledger_journals (tenant_id, company_id) VALUES ($1, $2)")
        .bind(tenant)
        .bind(company)
        .execute(&db.pool)
        .await
        .map(|_| ())
}

#[tokio::test]
async fn journal_for_a_company_that_does_not_exist_is_refused() {
    let db = TestDb::new().await;
    let err = insert_journal_for(&db, TENANT, MISSING).await.expect_err("no such company");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn journal_for_a_tenant_that_does_not_exist_is_refused() {
    let db = TestDb::new().await;
    let err = insert_journal_for(&db, MISSING, COMPANY).await.expect_err("no such tenant");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn company_of_a_tenant_that_does_not_exist_is_refused() {
    let db = TestDb::new().await;
    let mut conn = db.pool.acquire().await.expect("connect");
    let usd = usd_row(&db.pool, TENANT).await;
    let us = country_row(&db.pool, TENANT, "US").await;
    let err = insert_company(&mut conn, (MISSING, "Ghost Co", "GC"), (usd, us))
        .await
        .expect_err("no such tenant");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn company_cannot_use_another_tenants_currency() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let mut conn = db.pool.acquire().await.expect("connect");
    let usd = usd_row(&db.pool, TENANT).await;
    let own_us = country_row(&db.pool, OTHER_TENANT, "US").await;
    // `usd` is TENANT's dollar; the link is (OTHER_TENANT, usd), which does not exist.
    let err = insert_company(&mut conn, (OTHER_TENANT, "Other Co", "OC"), (usd, own_us))
        .await
        .expect_err("a link can't reach another tenant");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn abbreviation_is_unique_per_tenant() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let mut conn = db.pool.acquire().await.expect("connect");
    // The seed gave COMPANY the abbreviation TC.
    let usd = usd_row(&db.pool, TENANT).await;
    let us = country_row(&db.pool, TENANT, "US").await;
    let err = insert_company(&mut conn, (TENANT, "Twin Co", "TC"), (usd, us))
        .await
        .expect_err("TC is taken in this tenant");
    assert_eq!(sqlstate(&err).as_deref(), Some(UNIQUE_VIOLATION), "{err}");
    let other_usd = usd_row(&db.pool, OTHER_TENANT).await;
    let other_us = country_row(&db.pool, OTHER_TENANT, "US").await;
    insert_company(&mut conn, (OTHER_TENANT, "Twin Co", "TC"), (other_usd, other_us))
        .await
        .expect("another tenant may use TC");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn untrimmed_abbreviation_is_refused() {
    let db = TestDb::new().await;
    let bad = [" TC2 ", "TC2 ", "   ", "", "\t", "\n", "TC2\t", "\r\nTC2"];
    let usd = usd_row(&db.pool, TENANT).await;
    let us = country_row(&db.pool, TENANT, "US").await;
    for abbr in bad {
        let err = sqlx::query(
            "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
             VALUES ($1, 'Bad Co', 'Bad Co', $2, $3, $4)",
        )
        .bind(TENANT)
        .bind(abbr)
        .bind(us)
        .bind(usd)
        .execute(&db.pool)
        .await
        .expect_err("refused");
        assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{abbr:?}: {err}");
    }
    db.drop_db().await;
}

#[tokio::test]
async fn abbreviation_is_at_most_ten_characters() {
    let db = TestDb::new().await;
    let mut conn = db.pool.acquire().await.expect("connect");
    let usd = usd_row(&db.pool, TENANT).await;
    let us = country_row(&db.pool, TENANT, "US").await;
    let err = insert_company(&mut conn, (TENANT, "Long Co", "ABCDEFGHIJK"), (usd, us))
        .await
        .expect_err("eleven characters are more than a numbering series takes");
    assert_eq!(sqlstate(&err).as_deref(), Some(STRING_TOO_LONG), "{err}");
    insert_company(&mut conn, (TENANT, "Ten Co", "ABCDEFGHIJ"), (usd, us))
        .await
        .expect("ten characters fit");
    drop(conn);
    db.drop_db().await;
}

/// A tenant made before abbreviations were bounded, with companies of abbreviations `$abbrs`
/// (SQL: a `VALUES` list of `(name, abbr)`), as #58 stored them.
macro_rules! companies_before_the_bound {
    ($abbrs:literal) => {
        concat!(
            "INSERT INTO tenants (name) VALUES ('Earlier tenant'); ",
            "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) ",
            "SELECT c.tenant_id, v.name, v.name, v.abbr, k.id, c.id ",
            "FROM currency AS c ",
            "JOIN country AS k ON k.tenant_id = c.tenant_id AND k.code = 'DE' ",
            "CROSS JOIN (VALUES ",
            $abbrs,
            ") AS v (name, abbr) ",
            "WHERE c.code = 'EUR'"
        )
    };
}

#[tokio::test]
async fn the_migration_keeps_abbreviations_that_fit() {
    let rows = companies_before_the_bound!("('Ten Co', 'ABCDEFGHIJ'), ('Short Co', 'SC')");
    let (db, rest) = TestDb::migrated_over(BEFORE_ABBR_BOUND, rows).await;
    assert_eq!(rest, Ok(()));
    let abbrs: Vec<String> = sqlx::query("SELECT abbr::text FROM company ORDER BY id")
        .fetch_all(&db.pool)
        .await
        .expect("read the abbreviations")
        .iter()
        .map(|row| row.get::<String, _>(0))
        .collect();
    assert_eq!(abbrs, ["ABCDEFGHIJ", "SC"]);
    db.drop_db().await;
}

#[tokio::test]
async fn a_longer_abbreviation_stops_the_migration_and_is_kept() {
    let rows = companies_before_the_bound!(
        "('Eleven', 'ABCDEFGHIJK'), ('Twenty', 'ABCDEFGHIJKLMNOPQRST'), ('Ten', 'ABCDEFGHIJ')"
    );
    let (db, rest) = TestDb::migrated_over(BEFORE_ABBR_BOUND, rows).await;
    let error = rest.expect_err("two abbreviations are too long");
    assert!(error.contains(TWO_TOO_LONG), "{error}");
    let kept: i64 = sqlx::query("SELECT count(*) FROM company WHERE char_length(abbr) > 10")
        .fetch_one(&db.pool)
        .await
        .expect("count the long abbreviations")
        .get(0);
    assert_eq!(kept, 2, "nothing is cut");
    db.drop_db().await;
}

#[tokio::test]
async fn renaming_a_company_keeps_its_journals() {
    let db = TestDb::new().await;
    let journal =
        post(&db.pool, &[(1, USD, "100"), (2, USD, "-100")]).await.expect("a balanced journal");
    sqlx::query(
        "UPDATE company SET name = 'Renamed Co', company_name = 'Renamed Co' WHERE id = $1",
    )
    .bind(COMPANY)
    .execute(&db.pool)
    .await
    .expect("a company can be renamed");
    let owner: String = sqlx::query(
        "SELECT c.name::text FROM ledger_journals AS j \
           JOIN company AS c ON c.tenant_id = j.tenant_id AND c.id = j.company_id \
          WHERE j.id = $1",
    )
    .bind(journal)
    .fetch_one(&db.pool)
    .await
    .expect("the journal still names its company")
    .get(0);
    assert_eq!(owner, "Renamed Co");
    db.drop_db().await;
}

/// Default privileges a database may already hold, handing the application every table the owner
/// creates. The roles are cluster-wide and may not exist yet in a fresh cluster.
const GENEROUS_DEFAULTS: &str = "DO $$ BEGIN \
       CREATE ROLE erpcraft_owner NOLOGIN; \
     EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$; \
     DO $$ BEGIN \
       CREATE ROLE erpcraft_app NOLOGIN; \
     EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$; \
     ALTER DEFAULT PRIVILEGES FOR ROLE erpcraft_owner GRANT ALL ON TABLES TO erpcraft_app, PUBLIC";

#[tokio::test]
async fn default_privileges_do_not_let_the_application_create_tenants() {
    let db = TestDb::with_setup(GENEROUS_DEFAULTS).await;
    let mut conn = db.connect_as_app().await;
    let err = sqlx::query("INSERT INTO tenants (name) VALUES ('Sneaky')")
        .execute(&mut conn)
        .await
        .expect_err("the migration revokes what default privileges granted");
    assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{err}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn application_role_manages_companies_but_not_tenants() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let usd = usd_row(&db.pool, TENANT).await;
    let us = country_row(&db.pool, TENANT, "US").await;
    let id = insert_company(&mut conn, (TENANT, "App Co", "AC"), (usd, us))
        .await
        .expect("the application may create a company");
    sqlx::query("UPDATE company SET name = 'App Co Renamed' WHERE id = $1")
        .bind(id)
        .execute(&mut conn)
        .await
        .expect("the application may rename a company");
    insert_journal(&mut conn).await.expect("the application may post for a company");
    let tenants: i64 = sqlx::query("SELECT count(*) FROM tenants")
        .fetch_one(&mut conn)
        .await
        .expect("the application may read tenants")
        .get(0);
    assert_eq!(tenants, 1);
    let err = sqlx::query("INSERT INTO tenants (name) VALUES ('Sneaky')")
        .execute(&mut conn)
        .await
        .expect_err("creating a tenant is an administrator's job");
    assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{err}");
    drop(conn);
    db.drop_db().await;
}
