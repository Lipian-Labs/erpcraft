// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed's order over audit rows written before it existed (#50): the migration
//! `20261217090000_change_feed.sql` gives every row already in `audit_log` a transaction id,
//! that migration's own, and the feed reads those rows in the same order on every read, by id
//! among themselves and before every row written after the migration. Built only with
//! `--features postgres-tests`.
//!
//! Each test migrates a database up to the migration before the change feed, writes rows as a
//! database of that time would hold them, then runs the rest ([`TestDb::migrated_over`]). The
//! feed's read is erpcraft-server's (`src/changes/source.rs`, `RELEASED_AFTER` from the start,
//! every tenant), copied here as [`FEED_ORDER`]: this crate can't call the server, and the
//! server's tests can't migrate part of the way.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::time::{Duration, Instant};

use sqlx::PgPool;

use common::TestDb;

/// The migration just before `20261217090000_change_feed.sql`.
const BEFORE_CHANGE_FEED: i64 = 20_261_216_100_000;

/// A tenant and three of its audit rows, written before the change feed, one statement each, so
/// their ids grow in the order of their record ids (101, 102, 103).
const EARLIER_ROWS: &str = "\
    INSERT INTO tenants (name) VALUES ('Earlier tenant'); \
    INSERT INTO audit_log (tenant_id, record_type, record_id, operation, system_actor, changes) \
    VALUES ((SELECT id FROM tenants), 'company', 101, 'change', 'seeding', '{\"fields\": []}'); \
    INSERT INTO audit_log (tenant_id, record_type, record_id, operation, system_actor, changes) \
    VALUES ((SELECT id FROM tenants), 'company', 102, 'change', 'seeding', '{\"fields\": []}'); \
    INSERT INTO audit_log (tenant_id, record_type, record_id, operation, system_actor, changes) \
    VALUES ((SELECT id FROM tenants), 'company', 103, 'change', 'seeding', '{\"fields\": []}')";

/// The record ids of [`EARLIER_ROWS`], in the order they were written.
const EARLIER_RECORDS: [i64; 3] = [101, 102, 103];

/// The record ids of the rows the tests write after the migration, each in a transaction of its
/// own, in this order.
const LATER_RECORDS: [i64; 2] = [201, 202];

/// One more than the largest 32-bit transaction id: an `xid8` is the epoch times this plus the
/// 32-bit `xid` that system columns such as `xmin` hold.
const XID_EPOCH_SIZE: i64 = 4_294_967_296;

/// The feed's read from the start (erpcraft-server's `RELEASED_AFTER` with the position
/// `Position::START`, no tenant, record type or record, no limit): the released rows in position
/// order, as `(txid, id, record_id)`.
const FEED_ORDER: &str = "\
    WITH horizon AS MATERIALIZED (SELECT pg_snapshot_xmin(pg_current_snapshot()) AS xmin) \
    SELECT a.txid::text::bigint, a.id, a.record_id \
      FROM audit_log AS a \
     WHERE a.txid < (SELECT xmin FROM horizon) \
       AND (a.txid, a.id) > ('0'::xid8, 0::bigint) \
     ORDER BY a.txid, a.id";

/// A row as the feed reads it: `(txid, id, record_id)`.
type FeedRow = (i64, i64, i64);

/// How long the rows may take to be released: a transaction of another test still running in
/// the cluster (its migrations, say) holds every newer row back until it ends.
const RELEASE_WAIT: Duration = Duration::from_secs(15);

/// How often the feed is read again while rows are still held back.
const RECHECK: Duration = Duration::from_millis(50);

/// The database migrated over [`EARLIER_ROWS`], the rest of the migrations having succeeded.
async fn migrated_over_earlier_rows() -> TestDb {
    let (db, rest) = TestDb::migrated_over(BEFORE_CHANGE_FEED, EARLIER_ROWS).await;
    assert_eq!(rest, Ok(()), "the change feed's migration runs over existing rows");
    db
}

/// Writes one audit row of the earlier tenant's company `record_id`, in a transaction of its own.
async fn write_later_row(pool: &PgPool, record_id: i64) {
    sqlx::query(
        "INSERT INTO audit_log (tenant_id, record_type, record_id, operation, system_actor, \
                                changes) \
         VALUES ((SELECT id FROM tenants), 'company', $1, 'change', 'seeding', \
                 '{\"fields\": []}'::jsonb)",
    )
    .bind(record_id)
    .execute(pool)
    .await
    .expect("write a row after the migration");
}

/// The feed's read from the start, once `expected` rows are released (within [`RELEASE_WAIT`]).
async fn released_rows(pool: &PgPool, expected: usize) -> Vec<FeedRow> {
    let started = Instant::now();
    loop {
        let rows: Vec<FeedRow> =
            sqlx::query_as(FEED_ORDER).fetch_all(pool).await.expect("read the feed");
        assert!(rows.len() <= expected, "more rows than were written: {rows:?}");
        if rows.len() == expected {
            return rows;
        }
        let waited = started.elapsed();
        assert!(waited < RELEASE_WAIT, "{} of {expected} rows released: {rows:?}", rows.len());
        tokio::time::sleep(RECHECK).await;
    }
}

#[tokio::test]
async fn rows_written_before_the_change_feed_get_the_migrations_transaction_id() {
    let db = migrated_over_earlier_rows().await;
    let txids: Vec<i64> = sqlx::query_scalar("SELECT DISTINCT txid::text::bigint FROM audit_log")
        .fetch_all(&db.pool)
        .await
        .expect("read the transaction ids");
    assert_eq!(txids.len(), 1, "every earlier row has the same transaction id: {txids:?}");
    // The migration's transaction also created the feed's trigger: the catalogue row's `xmin` is
    // that transaction's id, without the epoch an `xid8` carries.
    let migration: i64 = sqlx::query_scalar(
        "SELECT xmin::text::bigint FROM pg_trigger \
          WHERE tgrelid = 'audit_log'::regclass AND tgname = 'audit_log_notify_feed'",
    )
    .fetch_one(&db.pool)
    .await
    .expect("read the trigger's transaction");
    assert_eq!(txids[0].rem_euclid(XID_EPOCH_SIZE), migration, "the migration's transaction id");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(&db.pool)
        .await
        .expect("count the rows");
    let earlier = i64::try_from(EARLIER_RECORDS.len()).expect("a handful of rows");
    assert_eq!(rows, earlier, "the migration keeps every earlier row");
    db.drop_db().await;
}

#[tokio::test]
async fn the_feed_reads_earlier_rows_in_one_order_and_before_later_ones() {
    let db = migrated_over_earlier_rows().await;
    for record_id in LATER_RECORDS {
        write_later_row(&db.pool, record_id).await;
    }
    let expected: Vec<i64> = EARLIER_RECORDS.iter().chain(&LATER_RECORDS).copied().collect();
    let first = released_rows(&db.pool, expected.len()).await;
    let second = released_rows(&db.pool, expected.len()).await;
    assert_eq!(first, second, "the same order on every read");

    let records: Vec<i64> = first.iter().map(|row| row.2).collect();
    assert_eq!(records, expected, "earlier rows by id, then later rows as they committed");
    let (earlier, later) = first.split_at(EARLIER_RECORDS.len());
    let migration = earlier[0].0;
    assert!(earlier.iter().all(|row| row.0 == migration), "{earlier:?}");
    assert!(earlier.windows(2).all(|pair| pair[0].1 < pair[1].1), "ids grow: {earlier:?}");
    assert!(later.iter().all(|row| row.0 > migration), "later transactions: {first:?}");
    assert!(later[0].0 < later[1].0, "each later row its own, newer transaction: {later:?}");
    db.drop_db().await;
}
