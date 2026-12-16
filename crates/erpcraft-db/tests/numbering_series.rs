// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres hands out numbering series numbers right (#63,
//! `migrations/20261213090000_numbering_series.sql`): many sessions at once never get the same
//! number, a rolled-back transaction leaves no gap, tenants, patterns and prefixes count apart,
//! the counter never wraps, and the application can't move a counter. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_meta::naming::{SeriesContext, SeriesDate, SeriesPattern};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use tokio::task::JoinSet;

use common::{
    CHECK_VIOLATION, FOREIGN_KEY_VIOLATION, INSUFFICIENT_PRIVILEGE, TENANT, TestDb, sqlstate,
};

/// A counter: tenant, series pattern and filled prefix.
type Key<'key> = (i64, &'key str, &'key str);

const SERIES: &str = "SINV-.YYYY.-.#####";
const PREFIX: &str = "SINV-2026-";
const KEY: Key<'static> = (TENANT, SERIES, PREFIX);
/// A second tenant, made by the test that needs one.
const OTHER_TENANT: i64 = 2;
/// An id no tenant has.
const MISSING_TENANT: i64 = 999;
/// `22003`: a number past what its type holds.
const NUMERIC_VALUE_OUT_OF_RANGE: &str = "22003";
/// Sessions taking numbers at once, each on a connection of its own.
const SESSIONS: u32 = 8;
/// Numbers each session takes, one transaction each.
const NUMBERS_PER_SESSION: i64 = 25;
/// How often to look for a session waiting on a lock before giving up: a bound, not a delay.
const MAX_POLLS: u32 = 100_000;
/// Acts as the application role until the transaction ends.
const AS_APP: &str = "SET LOCAL ROLE erpcraft_app";

/// The next number of `key`, in `conn`'s transaction if one is open. The function refuses a
/// caller not acting for the key's tenant (`20261227090000_tenant_isolation.sql`), so `conn` acts
/// for it first, for the session: a test connection, never the server's way.
async fn next(
    conn: &mut PgConnection,
    (tenant, series, prefix): Key<'_>,
) -> Result<i64, sqlx::Error> {
    sqlx::query("SELECT set_config('erpcraft.tenant_id', $1::bigint::text, false)")
        .bind(tenant)
        .execute(&mut *conn)
        .await?;
    let number: i64 = sqlx::query_scalar("SELECT numbering_series_next($1, $2, $3)")
        .bind(tenant)
        .bind(series)
        .bind(prefix)
        .fetch_one(conn)
        .await?;
    Ok(number)
}

/// Takes [`NUMBERS_PER_SESSION`] numbers of [`KEY`] as the application role, each in a
/// transaction of its own that commits.
async fn take_numbers(pool: PgPool) -> Vec<i64> {
    let mut taken = Vec::new();
    for _ in 0..NUMBERS_PER_SESSION {
        let mut tx = pool.begin().await.expect("begin");
        sqlx::raw_sql(AS_APP).execute(&mut *tx).await.expect("act as the application role");
        taken.push(next(&mut tx, KEY).await.expect("the next number"));
        tx.commit().await.expect("commit");
    }
    taken
}

/// Waits until a session of this database waits for a lock: the second taker, queued behind the
/// first on the counter's row. Polls a bounded number of times, with no clock.
async fn wait_for_a_lock_wait(pool: &PgPool) {
    for _ in 0..MAX_POLLS {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
              WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(pool)
        .await
        .expect("read pg_stat_activity");
        if waiting > 0 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the second session never waited for the counter's row");
}

#[tokio::test]
async fn concurrent_sessions_never_get_the_same_number() {
    let db = TestDb::new().await;
    let pool = PgPoolOptions::new()
        .max_connections(SESSIONS)
        .connect_with(db.admin.clone().database(&db.name))
        .await
        .expect("connect a pool to the test database");
    let mut sessions = JoinSet::new();
    for _ in 0..SESSIONS {
        sessions.spawn(take_numbers(pool.clone()));
    }
    let mut numbers = Vec::new();
    while let Some(taken) = sessions.join_next().await {
        numbers.extend(taken.expect("the session took all its numbers"));
    }
    numbers.sort_unstable();
    let expected: Vec<i64> = (1..=i64::from(SESSIONS) * NUMBERS_PER_SESSION).collect();
    assert_eq!(numbers, expected, "every number exactly once, none skipped");
    pool.close().await;
    db.drop_db().await;
}

#[tokio::test]
async fn a_rolled_back_transaction_leaves_no_gap() {
    let db = TestDb::new().await;
    let mut conn = db.pool.acquire().await.expect("a connection");
    assert_eq!(next(&mut conn, KEY).await.expect("the first number"), 1);
    let mut tx = db.pool.begin().await.expect("begin");
    assert_eq!(next(&mut tx, KEY).await.expect("the second number"), 2);
    tx.rollback().await.expect("roll back");
    assert_eq!(next(&mut conn, KEY).await.expect("the second number again"), 2);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_waiting_session_gets_the_number_a_rolled_back_one_gave_back() {
    let db = TestDb::new().await;
    let mut first = db.pool.begin().await.expect("begin");
    assert_eq!(next(&mut first, KEY).await.expect("the first number"), 1);
    // A second session asks for a number while the first holds the counter's row.
    let mut second = PgConnection::connect_with(&db.admin.clone().database(&db.name))
        .await
        .expect("connect to the test database");
    let waiting = tokio::spawn(async move {
        let number = next(&mut second, KEY).await;
        (second, number)
    });
    wait_for_a_lock_wait(&db.pool).await;
    first.rollback().await.expect("roll back");
    let (second, number) = waiting.await.expect("the second session ran to the end");
    assert_eq!(number.expect("the second session's number"), 1);
    drop(second);
    db.drop_db().await;
}

#[tokio::test]
async fn tenants_series_and_prefixes_count_apart() {
    let db = TestDb::new().await;
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO tenants (id, name) OVERRIDING SYSTEM VALUE VALUES ({OTHER_TENANT}, 'Other'); \
         {}",
        common::SYNC_IDS
    )))
    .execute(&db.pool)
    .await
    .expect("create the other tenant");
    let other_prefix = (TENANT, SERIES, "SINV-2027-");
    let other_series = (TENANT, "PINV-.YYYY.-.#####", PREFIX);
    let other_tenant = (OTHER_TENANT, SERIES, PREFIX);
    let mut conn = db.pool.acquire().await.expect("a connection");
    for (key, expected) in [
        (KEY, 1),
        (KEY, 2),
        (other_prefix, 1),
        (other_series, 1),
        (other_tenant, 1),
        (KEY, 3),
        (other_tenant, 2),
        (other_prefix, 2),
    ] {
        assert_eq!(next(&mut conn, key).await.expect("the next number"), expected, "{key:?}");
    }
    drop(conn);
    db.drop_db().await;
}

/// The names `erpcraft_meta::naming` writes with the numbers the database hands out: the year in
/// the pattern starts the count again.
#[tokio::test]
async fn names_start_again_when_the_year_changes() {
    let db = TestDb::new().await;
    let pattern = SeriesPattern::parse(SERIES).expect("the pattern is accepted");
    let mut conn = db.pool.acquire().await.expect("a connection");
    let mut names = Vec::new();
    for (year, month, day) in [(2026, 12, 30), (2026, 12, 31), (2027, 1, 1)] {
        let context = SeriesContext::on(SeriesDate::new(year, month, day).expect("a date"));
        let prefix = pattern.prefix(&context).expect("the prefix");
        let key = (TENANT, pattern.as_str(), prefix.as_str());
        let number = next(&mut conn, key).await.expect("a number");
        let number = u64::try_from(number).expect("counters are never negative");
        names.push(pattern.format(&context, number).expect("the name").name);
    }
    assert_eq!(names, ["SINV-2026-00001", "SINV-2026-00002", "SINV-2027-00001"]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_counter_never_wraps_or_goes_below_zero() {
    let db = TestDb::new().await;
    sqlx::query("INSERT INTO numbering_series VALUES ($1, $2, $3, $4)")
        .bind(TENANT)
        .bind(SERIES)
        .bind(PREFIX)
        .bind(i64::MAX)
        .execute(&db.pool)
        .await
        .expect("a counter at the largest bigint");
    let mut conn = db.pool.acquire().await.expect("a connection");
    let err = next(&mut conn, KEY).await.expect_err("there is no number past the largest bigint");
    assert_eq!(sqlstate(&err).as_deref(), Some(NUMERIC_VALUE_OUT_OF_RANGE), "{err}");
    let current: i64 = sqlx::query_scalar("SELECT current FROM numbering_series")
        .fetch_one(&mut *conn)
        .await
        .expect("read the counter");
    assert_eq!(current, i64::MAX, "the refused step left the counter as it was");

    let err = sqlx::query("INSERT INTO numbering_series VALUES ($1, 'X-.#', 'X-', -1)")
        .bind(TENANT)
        .execute(&mut *conn)
        .await
        .expect_err("a counter below zero");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    let err = next(&mut conn, (MISSING_TENANT, SERIES, PREFIX)).await.expect_err("no such tenant");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_application_takes_numbers_but_cannot_move_a_counter() {
    let db = TestDb::new().await;
    let mut app = db.connect_as_app().await;
    for expected in 1..=3 {
        assert_eq!(next(&mut app, KEY).await.expect("the application takes numbers"), expected);
    }
    let current: i64 = sqlx::query_scalar("SELECT current FROM numbering_series")
        .fetch_one(&mut app)
        .await
        .expect("the application may read the counters");
    assert_eq!(current, 3);
    for sql in [
        "UPDATE numbering_series SET current = 0",
        "DELETE FROM numbering_series",
        "TRUNCATE numbering_series",
        "INSERT INTO numbering_series VALUES (1, 'X-.#', 'X-', 0)",
        "CREATE OR REPLACE FUNCTION numbering_series_next(bigint, text, text) RETURNS bigint \
         LANGUAGE sql AS 'SELECT 1::bigint'",
        "ALTER FUNCTION numbering_series_next(bigint, text, text) SECURITY INVOKER",
    ] {
        let err = sqlx::query(sql).execute(&mut app).await.expect_err(sql);
        assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{sql}: {err}");
    }
    assert_eq!(next(&mut app, KEY).await.expect("the count goes on"), 4);
    drop(app);
    db.drop_db().await;
}
