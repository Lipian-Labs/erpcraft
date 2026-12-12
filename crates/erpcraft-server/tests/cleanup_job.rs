// SPDX-License-Identifier: AGPL-3.0-only
//! One clean-up run against a real Postgres, acting as the application role, called directly
//! with no timer (the schedule around it is tested in `src/cleanup/job.rs`): expired idempotency
//! keys and old rate-limit windows are deleted, in batches smaller than the backlog and no more
//! batches than the run may have, and live keys and recent windows stay. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_server::{CleanupConfig, CleanupReport, run_cleanup};

use common::{Fixture, TENANT};

/// Rows per delete statement in this test, smaller than the backlog of expired keys.
const BATCH: u32 = 2;

/// Expired keys written, so a run needs several batches.
const EXPIRED_KEYS: i64 = 5;

/// Writes an idempotency key for `user_id`: expired a day ago when `expired`, else live for a
/// day.
async fn write_key(fixture: &Fixture, (user_id, key, expired): (i64, &str, bool)) {
    let (created, expires) = if expired { ("-2 days", "-1 day") } else { ("0 days", "1 day") };
    sqlx::query(
        "INSERT INTO api_idempotency_keys \
             (tenant_id, user_id, idempotency_key, request_hash, created_at, expires_at) \
         VALUES ($1, $2, $3, $4, now() + $5::interval, now() + $6::interval)",
    )
    .bind(TENANT)
    .bind(user_id)
    .bind(key)
    .bind(vec![0_u8; 32])
    .bind(created)
    .bind(expires)
    .execute(&fixture.db.pool)
    .await
    .unwrap();
}

/// Writes a rate-limit counter for `bucket` whose window started `ago` (a Postgres interval).
async fn write_window(fixture: &Fixture, (bucket, ago): (&str, &str)) {
    sqlx::query(
        "INSERT INTO api_rate_limits (bucket, window_start, hits) \
         VALUES ($1, date_trunc('minute', now() - $2::interval), 1)",
    )
    .bind(bucket)
    .bind(ago)
    .execute(&fixture.db.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn expired_keys_and_old_windows_go_and_live_ones_stay() {
    let fixture = Fixture::new().await;
    // The background job's first run is an interval (minutes) away; stopping it keeps it out.
    fixture.state.stop_cleanup();
    let user = fixture.user("ana@example.com", &[]).await;
    let user_id = user.principal.user_id.0;
    for index in 0..EXPIRED_KEYS {
        write_key(&fixture, (user_id, &format!("expired-{index}"), true)).await;
    }
    write_key(&fixture, (user_id, "live", false)).await;
    write_window(&fixture, ("address:192.0.2.77", "2 hours")).await;
    write_window(&fixture, ("address:192.0.2.78", "1 minute")).await;

    // One batch per table: two of the five keys, and the one old window.
    let one = CleanupConfig { batch_size: BATCH, max_batches: 1, ..CleanupConfig::default() };
    let report = run_cleanup(&fixture.pool, &one).await.unwrap();
    assert_eq!(report, CleanupReport { keys: 2, windows: 1 });
    // As many batches as it takes: the other three keys, in two batches.
    let all = CleanupConfig { batch_size: BATCH, ..CleanupConfig::default() };
    let report = run_cleanup(&fixture.pool, &all).await.unwrap();
    assert_eq!(report, CleanupReport { keys: 3, windows: 0 });
    let report = run_cleanup(&fixture.pool, &all).await.unwrap();
    assert_eq!(report, CleanupReport::default());

    let pool = &fixture.db.pool;
    let live = "SELECT idempotency_key FROM api_idempotency_keys ORDER BY idempotency_key";
    let keys: Vec<String> = sqlx::query_scalar(live).fetch_all(pool).await.unwrap();
    assert_eq!(keys, ["live"]);
    let kept = "SELECT bucket FROM api_rate_limits WHERE bucket LIKE 'address:192.0.2.7%'";
    let buckets: Vec<String> = sqlx::query_scalar(kept).fetch_all(pool).await.unwrap();
    assert_eq!(buckets, ["address:192.0.2.78"]);
    fixture.finish().await;
}
