// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the Postgres test binaries (`ledger_constraints`, `ledger_roles`, `companies`,
//! `currencies`, `countries`, `tenant_settings`, `schema_drift`, `alter_apply`): a freshly
//! migrated database per test, seeded with one tenant, its US dollar and two companies in the
//! United States, an empty one for the tests that build tables without the migrations, and the
//! few helpers they share.
//!
//! Needs `ERPCRAFT_TEST_DATABASE_URL`: the URL of a throwaway Postgres as a superuser, who may
//! create databases and roles and act as any role (CI's service container, or a scratch cluster).
//! Each test makes its own database, migrates it and drops it ([`drop_database`], which also
//! outlasts sessions slow to end in a full parallel run), so tests share nothing but the
//! cluster-wide roles `erpcraft_owner` and `erpcraft_app`, which the migrations create only if
//! missing. Tests that need a role with bad privileges make a throwaway one of their own.
//!
//! Row-level security (`20261227090000_tenant_isolation.sql`) holds the application role to the
//! tenant in `erpcraft.tenant_id`: [`TestDb::connect_as_app`] acts for [`TENANT`] for the whole
//! connection, [`TestDb::connect_as_app_for`] for another and
//! [`TestDb::connect_as_app_without_tenant`] for none. The superuser of the pool sees every
//! tenant, but the functions that take a tenant refuse any caller not acting for it, so a test
//! calls them in [`begin_for`]'s transaction or on a connection given [`act_for`].
// Each test binary compiles this module and uses only part of it.
#![allow(dead_code)]

use std::process;
use std::str::FromStr;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, Executor, PgConnection, Postgres, Row, Transaction};
use tokio::sync::RwLock;

use erpcraft_db::MIGRATOR;

pub const DATABASE_URL_VAR: &str = "ERPCRAFT_TEST_DATABASE_URL";
pub const CHECK_VIOLATION: &str = "23514";
pub const RESTRICT_VIOLATION: &str = "23001";
pub const FOREIGN_KEY_VIOLATION: &str = "23503";
pub const NOT_NULL_VIOLATION: &str = "23502";
pub const INSUFFICIENT_PRIVILEGE: &str = "42501";
pub const INVALID_ROLE_SPECIFICATION: &str = "0P000";
/// `DROP DATABASE` found sessions still in the database ("being accessed by other users").
pub const OBJECT_IN_USE: &str = "55006";
/// How many times [`drop_database`] asks for a drop that found sessions still in the database.
pub const DROP_ATTEMPTS: u32 = 4;
pub const APP_ROLE: &str = "erpcraft_app";
pub const OWNER_ROLE: &str = "erpcraft_owner";
pub const TENANT: i64 = 1;
/// A second tenant, made by the tests that need one ([`add_other_tenant`]).
pub const OTHER_TENANT: i64 = 2;
pub const COMPANY: i64 = 1;
pub const OTHER_COMPANY: i64 = 2;
pub const UNIQUE_VIOLATION: &str = "23505";
pub const USD: i16 = 840;
pub const EUR: i16 = 978;

static NEXT_NAME: AtomicU32 = AtomicU32::new(0);

/// Held shared by every migration run, and exclusively by the one test that makes a non-superuser
/// runner a member of the cluster-wide `erpcraft_owner` while it migrates: any other migration
/// running meanwhile would see a member that is not its own runner and refuse, as it should.
/// The lock is per process, which covers `cargo test` (one process per test binary, the binaries
/// one after another); a runner that starts a process per test would need its own serialisation.
pub static MIGRATIONS: LazyLock<RwLock<()>> = LazyLock::new(|| RwLock::new(()));

/// The superuser connection options from `ERPCRAFT_TEST_DATABASE_URL`.
pub fn admin_options() -> PgConnectOptions {
    let url = std::env::var(DATABASE_URL_VAR).unwrap_or_else(|_| {
        panic!("set {DATABASE_URL_VAR} to a Postgres URL whose role can create databases")
    });
    PgConnectOptions::from_str(&url).expect("parse the database URL")
}

/// A name no other database or role of this test run has: `prefix`, the process id and a counter.
/// Safe to splice into SQL: a fixed lowercase prefix and two integers.
pub fn unique_name(prefix: &str) -> String {
    let n = NEXT_NAME.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}_{}_{n}", process::id())
}

/// A freshly migrated database of its own, dropped by [`TestDb::drop_db`].
pub struct TestDb {
    pub admin: PgConnectOptions,
    pub name: String,
    pub pool: PgPool,
}

impl TestDb {
    pub async fn new() -> Self {
        Self::with_setup("").await
    }

    /// Like [`TestDb::new`], but runs `setup` (SQL from the test itself) in the empty database
    /// before the migrations, to stand for what an existing database may already hold.
    pub async fn with_setup(setup: &'static str) -> Self {
        let db = Self::empty().await;
        sqlx::raw_sql(setup).execute(&db.pool).await.expect("run the test's setup");
        let shared = MIGRATIONS.read().await;
        MIGRATOR.run(&db.pool).await.expect("run the migrations");
        drop(shared);
        seed(&db.pool).await;
        db
    }

    /// A database migrated as far as `version`, given `rows` (SQL from the test itself), then
    /// migrated the rest of the way: what the later migrations make of rows that were there
    /// first. Not seeded; the second value is how the later migrations ended.
    pub async fn migrated_over(version: i64, rows: &'static str) -> (Self, Result<(), String>) {
        let db = Self::empty().await;
        let shared = MIGRATIONS.read().await;
        MIGRATOR.run_to(version, &db.pool).await.expect("run the earlier migrations");
        sqlx::raw_sql(rows).execute(&db.pool).await.expect("insert the test's rows");
        let rest = MIGRATOR.run(&db.pool).await.map_err(|error| format!("{error:?}"));
        drop(shared);
        (db, rest)
    }

    /// A new, empty database and a pool on it: no migrations, no rows. Dropped by
    /// [`TestDb::drop_db`] like the others.
    pub async fn empty() -> Self {
        let admin = admin_options();
        let name = unique_name("erpcraft_test");

        let mut conn = PgConnection::connect_with(&admin).await.expect("connect");
        // The name is built above from a fixed prefix and two integers.
        conn.execute(AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .await
            .expect("create the test database");
        conn.close().await.expect("close");

        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect_with(admin.clone().database(&name))
            .await
            .expect("connect to the test database");
        Self { admin, name, pool }
    }

    /// Closes the pool (waiting until its connections are closed on this side) and drops the
    /// database ([`drop_database`]).
    pub async fn drop_db(self) {
        self.pool.close().await;
        let mut conn = PgConnection::connect_with(&self.admin).await.expect("connect");
        drop_database(&mut conn, &self.name).await;
        conn.close().await.expect("close");
    }

    /// A connection of its own (not from the pool) acting as the application role for
    /// [`TENANT`], for the whole connection, so neither the role nor the tenant ever leaks into
    /// another test's connection.
    pub async fn connect_as_app(&self) -> PgConnection {
        self.connect_as_app_for(TENANT).await
    }

    /// Like [`TestDb::connect_as_app`], acting for `tenant` instead.
    pub async fn connect_as_app_for(&self, tenant: i64) -> PgConnection {
        let mut conn = self.connect_as_app_without_tenant().await;
        act_for(&mut conn, tenant).await;
        conn
    }

    /// A connection of its own acting as the application role for no tenant: row-level security
    /// shows it no row of any per-tenant table and lets it write none.
    pub async fn connect_as_app_without_tenant(&self) -> PgConnection {
        let mut conn = PgConnection::connect_with(&self.admin.clone().database(&self.name))
            .await
            .expect("connect to the test database");
        conn.execute(AssertSqlSafe(format!("SET ROLE {APP_ROLE}")))
            .await
            .expect("act as the application role");
        conn
    }

    /// Rows in `table`, one of the ledger tables named by the tests.
    pub async fn count(&self, table: &'static str) -> i64 {
        sqlx::query(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&self.pool)
            .await
            .expect("count rows")
            .get(0)
    }
}

/// Drops database `name` over `conn`, an admin connection to another database, whatever sessions
/// are still in it. `name` comes from [`unique_name`], so it is safe to splice into SQL.
///
/// `DROP DATABASE ... WITH (FORCE)` takes the database's lock (a connection starting meanwhile
/// waits on it and is not counted), signals every session in it to end, and waits up to five
/// seconds for them to leave; one still there fails the drop with [`OBJECT_IN_USE`] ("being
/// accessed by other users"). A session whose client has closed it, or which the drop signalled,
/// can take longer than that to exit on a cluster loaded by a full parallel run, so the drop is
/// asked again, up to [`DROP_ATTEMPTS`] times, each giving those sessions five seconds more.
/// Between attempts the failed drop has released its lock, so connections are refused first
/// (`ALLOW_CONNECTIONS false`): otherwise a client that reconnects by itself (the server's change
/// feed reopens its listening connection) could start a new session before every attempt. A drop
/// that still fails names the sessions left, from `pg_stat_activity`.
pub async fn drop_database(conn: &mut PgConnection, name: &str) {
    let refuse = format!("ALTER DATABASE {name} ALLOW_CONNECTIONS false");
    sqlx::raw_sql(AssertSqlSafe(refuse))
        .execute(&mut *conn)
        .await
        .expect("refuse new connections to the test database");
    for attempt in 1..=DROP_ATTEMPTS {
        let statement = format!("DROP DATABASE {name} WITH (FORCE)");
        let error = match sqlx::raw_sql(AssertSqlSafe(statement)).execute(&mut *conn).await {
            Ok(_) => return,
            Err(error) => error,
        };
        if attempt == DROP_ATTEMPTS || sqlstate(&error).as_deref() != Some(OBJECT_IN_USE) {
            let sessions = sessions_in(conn, name).await;
            panic!("drop the test database {name} (attempt {attempt}): {error}; left: {sessions}");
        }
    }
}

/// One session of `pg_stat_activity`: process id, kind, state, what it waits for, its query.
type SessionRow = (i32, String, String, String, String);

/// The sessions in database `name` (process id, kind, state, what it waits for, its query), for
/// the message of a drop that failed.
async fn sessions_in(conn: &mut PgConnection, name: &str) -> String {
    let sessions: Result<Vec<SessionRow>, sqlx::Error> = sqlx::query_as(
        "SELECT pid, coalesce(backend_type, ''), coalesce(state, ''), \
                    coalesce(wait_event_type || ':' || wait_event, ''), \
                    coalesce(left(query, 80), '') \
               FROM pg_stat_activity WHERE datname = $1",
    )
    .bind(name)
    .fetch_all(&mut *conn)
    .await;
    format!("{sessions:?}")
}

/// Moves each identity past the ids that inserts with `OVERRIDING SYSTEM VALUE` set by hand, so
/// the next generated id is free.
pub const SYNC_IDS: &str = "SELECT setval(pg_get_serial_sequence('tenants', 'id'), max(id)) FROM tenants; \
     SELECT setval(pg_get_serial_sequence('currency', 'id'), max(id)) FROM currency; \
     SELECT setval(pg_get_serial_sequence('company', 'id'), max(id)) FROM company";

/// SQL for the id of `tenant`'s US dollar row in `currency`, which every tenant gets when it is
/// created (`20261211100000_currencies.sql`).
pub fn usd_row_sql(tenant: i64) -> String {
    format!("SELECT id FROM currency WHERE tenant_id = {tenant} AND code = 'USD'")
}

/// The id of `tenant`'s US dollar row in `currency`.
pub async fn usd_row(pool: &PgPool, tenant: i64) -> i64 {
    sqlx::query(AssertSqlSafe(usd_row_sql(tenant)))
        .fetch_one(pool)
        .await
        .expect("every tenant has the US dollar")
        .get(0)
}

/// SQL for the id of `tenant`'s country with ISO code `code` (a test's constant), which every
/// tenant gets when it is created (`20261214090000_countries.sql`).
pub fn country_row_sql(tenant: i64, code: &str) -> String {
    format!("SELECT id FROM country WHERE tenant_id = {tenant} AND code = '{code}'")
}

/// The id of `tenant`'s country with ISO code `code`.
pub async fn country_row(pool: &PgPool, tenant: i64, code: &str) -> i64 {
    sqlx::query(AssertSqlSafe(country_row_sql(tenant, code)))
        .fetch_one(pool)
        .await
        .expect("every tenant has the ISO countries")
        .get(0)
}

/// Creates `TENANT` (which gets its currencies and countries with it) and its companies `COMPANY`
/// and `OTHER_COMPANY` in the United States, with fixed ids, so journals can name them. Ids are
/// identities, so the inserts override them, then [`SYNC_IDS`] moves the identities on.
async fn seed(pool: &PgPool) {
    let usd = usd_row_sql(TENANT);
    let us = country_row_sql(TENANT, "US");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO tenants (id, name) OVERRIDING SYSTEM VALUE VALUES ({TENANT}, 'Test tenant'); \
         INSERT INTO company \
           (tenant_id, id, name, company_name, abbr, country, default_currency) \
           OVERRIDING SYSTEM VALUE VALUES \
           ({TENANT}, {COMPANY}, 'Test Co', 'Test Co', 'TC', ({us}), ({usd})), \
           ({TENANT}, {OTHER_COMPANY}, 'Other Co', 'Other Co', 'OC', ({us}), ({usd})); \
         {SYNC_IDS}"
    )))
    .execute(pool)
    .await
    .expect("create the test tenant, currency and companies");
}

/// Creates `OTHER_TENANT`, which gets its own currencies, countries and settings row with it.
pub async fn add_other_tenant(db: &TestDb) {
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO tenants (id, name) OVERRIDING SYSTEM VALUE VALUES ({OTHER_TENANT}, 'Other'); \
         {SYNC_IDS}"
    )))
    .execute(&db.pool)
    .await
    .expect("create the other tenant");
}

/// Makes `conn` act for `tenant` until it closes or is told otherwise (`erpcraft.tenant_id` for
/// the session; a transaction that sets it for itself goes back to this when it ends). Test
/// connections only: the server sets it for one transaction at a time.
pub async fn act_for(conn: &mut PgConnection, tenant: i64) {
    sqlx::query("SELECT set_config('erpcraft.tenant_id', $1::bigint::text, false)")
        .bind(tenant)
        .execute(&mut *conn)
        .await
        .expect("act for the tenant");
}

/// Makes `conn` act for no tenant again, for the session.
pub async fn act_for_none(conn: &mut PgConnection) {
    sqlx::query("SELECT set_config('erpcraft.tenant_id', '', false)")
        .execute(&mut *conn)
        .await
        .expect("act for no tenant");
}

/// A transaction on `pool` acting for `tenant` until it ends, as the server begins one.
pub async fn begin_for(pool: &PgPool, tenant: i64) -> Transaction<'static, Postgres> {
    let mut tx = pool.begin().await.expect("begin");
    sqlx::query("SELECT set_config('erpcraft.tenant_id', $1::bigint::text, true)")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("act for the tenant in the transaction");
    tx
}

/// The SQLSTATE of a database error, if `err` is one.
pub fn sqlstate(err: &sqlx::Error) -> Option<String> {
    err.as_database_error().and_then(|db| db.code()).map(|code| code.into_owned())
}

/// Inserts a journal for `TENANT`'s `COMPANY` and returns its id.
pub async fn insert_journal(conn: &mut PgConnection) -> Result<i64, sqlx::Error> {
    Ok(sqlx::query(
        "INSERT INTO ledger_journals (tenant_id, company_id) VALUES ($1, $2) RETURNING id",
    )
    .bind(TENANT)
    .bind(COMPANY)
    .fetch_one(conn)
    .await?
    .get(0))
}

/// Inserts a journal and its `(account, currency, amount)` lines in one transaction and commits.
pub async fn post(pool: &PgPool, lines: &[(i64, i16, &str)]) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let journal = insert_journal(&mut tx).await?;
    for &(account, currency, amount) in lines {
        // The balance check waits for COMMIT; a line's own checks and keys (its currency's range,
        // the tenant having that currency) refuse it here.
        sqlx::query(
            "INSERT INTO ledger_postings \
             (tenant_id, company_id, journal_id, account_id, currency, amount) \
             VALUES ($1, $2, $3, $4, $5, $6::numeric)",
        )
        .bind(TENANT)
        .bind(COMPANY)
        .bind(journal)
        .bind(account)
        .bind(currency)
        .bind(amount)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(journal)
}
