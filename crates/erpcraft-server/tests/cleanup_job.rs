// SPDX-License-Identifier: AGPL-3.0-only
//! The clean-up job against a real Postgres, acting as the application role: expired
//! idempotency keys and old rate-limit windows are deleted, in batches smaller than the backlog,
//! and live keys and recent windows stay. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::time::Duration;

use erpcraft_server::{CleanupConfig, Config};

use common::{Fixture, TENANT};

/// The job's interval in this test: short, so a run comes soon after the rows are written.
const INTERVAL: Duration = Duration::from_millis(50);

/// Rows per delete statement in this test, smaller than the backlog of expired keys.
const BATCH: u32 = 2;

/// Expired keys written, so a run needs several batches.
const EXPIRED_KEYS: i64 = 5;

/// How often the test looks whether the job has run, and how long it waits between looks.
const LOOKS: u32 = 200;
const LOOK_EVERY: Duration = Duration::from_millis(50);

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

async fn count(fixture: &Fixture, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(&fixture.db.pool).await.unwrap()
}

const EXPIRED: &str = "SELECT count(*) FROM api_idempotency_keys WHERE expires_at <= now()";
const OLD: &str =
    "SELECT count(*) FROM api_rate_limits WHERE window_start < now() - interval '1 hour'";

/// Whether no expired key and no old window is left.
async fn swept(fixture: &Fixture) -> bool {
    count(fixture, EXPIRED).await == 0 && count(fixture, OLD).await == 0
}

#[tokio::test]
async fn expired_keys_and_old_windows_go_and_live_ones_stay() {
    let cleanup =
        CleanupConfig { interval: INTERVAL, batch_size: BATCH, ..CleanupConfig::default() };
    let fixture = Fixture::with_config(Config { cleanup, ..Config::default() }).await;
    let user = fixture.user("ana@example.com", &[]).await;
    let user_id = user.principal.user_id.0;
    for index in 0..EXPIRED_KEYS {
        write_key(&fixture, (user_id, &format!("expired-{index}"), true)).await;
    }
    write_key(&fixture, (user_id, "live", false)).await;
    write_window(&fixture, ("address:192.0.2.77", "2 hours")).await;
    write_window(&fixture, ("address:192.0.2.78", "1 minute")).await;

    let mut done = false;
    for _ in 0..LOOKS {
        if swept(&fixture).await {
            done = true;
            break;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    assert!(done, "the clean-up never deleted the expired rows");

    let pool = &fixture.db.pool;
    let live = "SELECT idempotency_key FROM api_idempotency_keys ORDER BY idempotency_key";
    let keys: Vec<String> = sqlx::query_scalar(live).fetch_all(pool).await.unwrap();
    assert_eq!(keys, ["live"]);
    let kept = "SELECT bucket FROM api_rate_limits WHERE bucket LIKE 'address:192.0.2.7%'";
    let buckets: Vec<String> = sqlx::query_scalar(kept).fetch_all(pool).await.unwrap();
    assert_eq!(buckets, ["address:192.0.2.78"]);
    fixture.finish().await;
}
