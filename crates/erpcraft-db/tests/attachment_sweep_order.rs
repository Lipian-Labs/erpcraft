// SPDX-License-Identifier: AGPL-3.0-only
//! The order erpcraft-files' sweep takes the queue in (#45,
//! `20270102090000_attachment_sweep_tried_at.sql`), against the migrated database: entries no
//! sweep has tried come first, oldest first, then the least recently tried; a sweep records each
//! try with the database's clock, skips an entry another transaction holds without waiting, and
//! says when one has gone; and entries whose removal keeps failing, more than one batch of them,
//! no longer hold back a healthy entry queued after them. Built only with
//! `--features postgres-tests`.
//!
//! The entries are queued here directly, as the superuser, with set times, so the order does not
//! hang on how fast the test runs; their contents need no rows and no stored bytes, since a sweep
//! of an entry no row names only asks the store to remove the content.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::collections::HashSet;
use std::io;

use bytes::Bytes;
use erpcraft_files::checks::UploadLimits;
use erpcraft_files::{AttachmentService, ContentKey, ContentStore, StorageError, SweepReport};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Executor, PgConnection};

use common::{APP_ROLE, TENANT, TestDb};

/// Queues `$2` for the seeded tenant `$1`, `$3` seconds after the start of 2026, tried `$4`
/// seconds after it (never, when NULL).
const QUEUE_ENTRY: &str = "\
    INSERT INTO attachment_sweep_queue (tenant_id, sha256, queued_at, tried_at) \
    VALUES ($1, $2, \
            timestamptz '2026-01-01 00:00:00+00' + make_interval(secs => $3::float8), \
            timestamptz '2026-01-01 00:00:00+00' + make_interval(secs => $4::float8))";

/// How many entries a pass of the starvation test takes.
const BATCH: i64 = 2;

/// Entries whose removal fails in the starvation test: more than two batches.
const FAILING: u32 = 5;

/// The digest number of the healthy entry, queued after every failing one.
const HEALTHY: u32 = 100;

/// The most passes the healthy entry may wait: failing entries ahead of it divided by the batch
/// (5 / 2, rounded down), plus one. Before #45 it waited for ever.
const MAX_PASSES: u32 = 3;

/// A digest made from `n`: 64 lower-case hex digits, as the queue's check wants.
fn digest(n: u32) -> String {
    format!("{n:064x}")
}

/// A content store that holds nothing: removing a chosen digest's content fails, removing any
/// other's succeeds (nothing there is not an error).
struct FailingStore {
    failing: HashSet<String>,
}

impl ContentStore for FailingStore {
    async fn put(&self, _key: &ContentKey, _content: Bytes) -> Result<(), StorageError> {
        Ok(())
    }

    async fn get(&self, _key: &ContentKey) -> Result<Bytes, StorageError> {
        Err(StorageError::NotFound)
    }

    async fn delete(&self, key: &ContentKey) -> Result<(), StorageError> {
        if self.failing.contains(key.digest.as_str()) {
            // Any failure will do: the sweep counts it and keeps the entry.
            return Err(StorageError::Folder(io::Error::other("the test's store refuses it")));
        }
        Ok(())
    }

    async fn exists(&self, _key: &ContentKey) -> Result<bool, StorageError> {
        Ok(false)
    }
}

/// Queues `digest` with the times [`QUEUE_ENTRY`] takes.
async fn queue(db: &TestDb, digest: &str, (queued, tried): (i64, Option<i64>)) {
    sqlx::query(QUEUE_ENTRY)
        .bind(TENANT)
        .bind(digest)
        .bind(queued)
        .bind(tried)
        .execute(&db.pool)
        .await
        .expect("queue the entry");
}

/// The digests `attachment_sweep_next` lists, in its order, read as the application role with no
/// tenant set, as the sweep reads them.
async fn next_order(conn: &mut PgConnection) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT n.sha256 FROM attachment_sweep_next(100) WITH ORDINALITY \
             AS n(tenant_id, sha256, place) \
          ORDER BY n.place",
    )
    .fetch_all(conn)
    .await
    .expect("read the sweep's next entries")
}

/// What `attachment_sweep_mark_tried` answers for `digest` of the seeded tenant.
async fn mark_tried(conn: &mut PgConnection, digest: &str) -> String {
    sqlx::query_scalar("SELECT attachment_sweep_mark_tried($1, $2)")
        .bind(TENANT)
        .bind(digest)
        .fetch_one(conn)
        .await
        .expect("mark the try")
}

/// Whether `digest` is still queued, of any tenant.
async fn is_queued(db: &TestDb, digest: &str) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT FROM attachment_sweep_queue WHERE sha256 = $1)")
        .bind(digest)
        .fetch_one(&db.pool)
        .await
        .expect("look in the queue")
}

/// A pool acting as the application role with no tenant set, as erpcraft-server's sweep runs.
async fn app_pool(db: &TestDb) -> PgPool {
    PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                conn.execute(AssertSqlSafe(format!("SET ROLE {APP_ROLE}"))).await?;
                Ok(())
            })
        })
        .connect_with(db.admin.clone().database(&db.name))
        .await
        .expect("connect as the application role")
}

#[tokio::test]
async fn never_tried_entries_come_first_then_the_least_recently_tried() {
    let db = TestDb::new().await;
    // Queued in this order; tried at 20 s, 10 s, never, never, 10 s.
    queue(&db, &digest(1), (0, Some(20))).await;
    queue(&db, &digest(2), (1, Some(10))).await;
    queue(&db, &digest(3), (2, None)).await;
    queue(&db, &digest(4), (3, None)).await;
    queue(&db, &digest(5), (4, Some(10))).await;
    let mut conn = db.connect_as_app_without_tenant().await;

    let order = next_order(&mut conn).await;

    // Never tried, oldest first; then by the last try; 2 and 5 tried at once, so by age.
    assert_eq!(order, [digest(3), digest(4), digest(2), digest(5), digest(1)]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_try_is_stamped_by_the_database_and_moves_the_entry_behind_the_untried() {
    let db = TestDb::new().await;
    queue(&db, &digest(1), (0, None)).await;
    queue(&db, &digest(2), (1, None)).await;
    let mut conn = db.connect_as_app_without_tenant().await;
    let before: String = sqlx::query_scalar("SELECT clock_timestamp()::text")
        .fetch_one(&db.pool)
        .await
        .expect("read the database's clock");

    assert_eq!(mark_tried(&mut conn, &digest(1)).await, "tried");

    let stamped: bool = sqlx::query_scalar(
        "SELECT tried_at BETWEEN $1::timestamptz AND clock_timestamp() \
           FROM attachment_sweep_queue WHERE sha256 = $2",
    )
    .bind(before)
    .bind(digest(1))
    .fetch_one(&db.pool)
    .await
    .expect("read the try");
    assert!(stamped, "the try carries the database's time of the call");
    assert_eq!(next_order(&mut conn).await, [digest(2), digest(1)]);
    assert_eq!(mark_tried(&mut conn, &digest(3)).await, "gone", "no such entry");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn an_entry_another_transaction_holds_is_skipped_without_waiting() {
    let db = TestDb::new().await;
    queue(&db, &digest(1), (0, None)).await;
    let mut conn = db.connect_as_app_without_tenant().await;
    // Were the mark to wait for the holder, the test would fail here instead of hanging.
    sqlx::query("SET statement_timeout = '10s'").execute(&mut conn).await.expect("bound the wait");
    // Holds the entry's row as a sweep that has taken it does.
    let mut holder = db.pool.begin().await.expect("begin");
    sqlx::query("SELECT FROM attachment_sweep_queue WHERE sha256 = $1 FOR UPDATE")
        .bind(digest(1))
        .execute(&mut *holder)
        .await
        .expect("hold the entry");

    assert_eq!(mark_tried(&mut conn, &digest(1)).await, "busy");

    holder.rollback().await.expect("let the entry go");
    let untried: bool =
        sqlx::query_scalar("SELECT tried_at IS NULL FROM attachment_sweep_queue WHERE sha256 = $1")
            .bind(digest(1))
            .fetch_one(&db.pool)
            .await
            .expect("read the try");
    assert!(untried, "a skipped entry is not marked");
    assert_eq!(mark_tried(&mut conn, &digest(1)).await, "tried");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn failing_entries_beyond_one_batch_do_not_starve_a_healthy_one_queued_after_them() {
    let db = TestDb::new().await;
    let failing: HashSet<String> = (1..=FAILING).map(digest).collect();
    for (queued, number) in (1..=FAILING).enumerate() {
        let queued = i64::try_from(queued).expect("a small number");
        queue(&db, &digest(number), (queued, None)).await;
    }
    queue(&db, &digest(HEALTHY), (i64::from(HEALTHY), None)).await;
    let pool = app_pool(&db).await;
    let schema = erpcraft_core::platform_schema().expect("the platform schema is accepted");
    let files = AttachmentService::new(FailingStore { failing }, schema, UploadLimits::default());

    let mut reports: Vec<SweepReport> = Vec::new();
    for _ in 1..=MAX_PASSES {
        reports.push(files.sweep(&pool, BATCH).await.expect("sweep"));
        if !is_queued(&db, &digest(HEALTHY)).await {
            break;
        }
    }

    assert!(!is_queued(&db, &digest(HEALTHY)).await, "removed within {MAX_PASSES} passes");
    let removed: u64 = reports.iter().map(|report| report.removed).sum();
    assert_eq!(removed, 1, "only the healthy entry's content");
    assert!(reports.iter().all(|report| report.first_error.is_some()), "each pass met failures");
    // Every failing entry stays queued, tried once, two by two and then the last: the least
    // recently tried come first.
    let mut conn = db.connect_as_app_without_tenant().await;
    let expected: Vec<String> = (1..=FAILING).map(digest).collect();
    assert_eq!(next_order(&mut conn).await, expected);
    pool.close().await;
    drop(conn);
    db.drop_db().await;
}
