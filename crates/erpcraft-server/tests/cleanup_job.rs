// SPDX-License-Identifier: AGPL-3.0-only
//! One clean-up run against a real Postgres, acting as the application role, called directly
//! with no timer (the schedule around it is tested in `src/cleanup/job.rs`): expired idempotency
//! keys and old rate-limit windows are deleted, in batches smaller than the backlog and no more
//! batches than the run may have, and live keys and recent windows stay. Built only with
//! `--features postgres-tests`. The application role can delete only through the two bounded
//! functions, which keep a window still counting whatever retention they are given.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_server::{CleanupConfig, CleanupReport, run_cleanup};

use common::{Fixture, TENANT};

/// Rows per delete statement in this test, smaller than the backlog of expired keys.
const BATCH: u32 = 2;

/// Expired keys written, so a run needs several batches.
const EXPIRED_KEYS: i64 = 5;

/// Writes an idempotency key for `user_id` that expires `expires` from now (a Postgres
/// interval, negative for a key that has expired), created a day before that.
async fn write_key(fixture: &Fixture, (user_id, key, expires): (i64, &str, &str)) {
    sqlx::query(
        "INSERT INTO api_idempotency_keys \
             (tenant_id, user_id, idempotency_key, request_hash, created_at, expires_at) \
         VALUES ($1, $2, $3, $4, now() + $5::interval - interval '1 day', now() + $5::interval)",
    )
    .bind(TENANT)
    .bind(user_id)
    .bind(key)
    .bind(vec![0_u8; 32])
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
        write_key(&fixture, (user_id, &format!("expired-{index}"), "-1 day")).await;
    }
    write_key(&fixture, (user_id, "live", "1 day")).await;
    // Expired, but within the 10-minute grace period a write that began before expiry may still
    // be inside: kept.
    write_key(&fixture, (user_id, "recent", "-5 minutes")).await;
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
    assert_eq!(keys, ["live", "recent"]);
    let kept = "SELECT bucket FROM api_rate_limits WHERE bucket LIKE 'address:192.0.2.7%'";
    let buckets: Vec<String> = sqlx::query_scalar(kept).fetch_all(pool).await.unwrap();
    assert_eq!(buckets, ["address:192.0.2.78"]);
    fixture.finish().await;
}

/// Postgres' `insufficient_privilege`.
const INSUFFICIENT_PRIVILEGE: &str = "42501";

#[tokio::test]
async fn the_application_role_deletes_only_through_the_bounded_functions() {
    let fixture = Fixture::new().await;
    fixture.state.stop_cleanup();
    // Windows that started 5 and 20 minutes ago, either side of the 11-minute floor.
    let windows = [("address:192.0.2.80", "5 minutes"), ("address:192.0.2.81", "20 minutes")];
    for (bucket, ago) in windows {
        sqlx::query(
            "INSERT INTO api_rate_limits (bucket, window_start, hits) \
             VALUES ($1, now() - $2::interval, 1)",
        )
        .bind(bucket)
        .bind(ago)
        .execute(&fixture.db.pool)
        .await
        .unwrap();
    }

    for table in ["DELETE FROM api_rate_limits", "DELETE FROM api_idempotency_keys"] {
        let error = sqlx::query(table).execute(&fixture.pool).await.unwrap_err();
        let code = error.as_database_error().and_then(|error| error.code());
        assert_eq!(code.as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{table}");
    }

    // A retention of none is raised by the function itself to a window's length plus the grace
    // period (660 seconds): the window ended less than that ago stays.
    let deleted: i64 = sqlx::query_scalar("SELECT api_delete_old_rate_limit_windows(100, 0)")
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(deleted, 1);
    let kept = "SELECT bucket FROM api_rate_limits WHERE bucket LIKE 'address:192.0.2.8%'";
    let buckets: Vec<String> = sqlx::query_scalar(kept).fetch_all(&fixture.pool).await.unwrap();
    assert_eq!(buckets, ["address:192.0.2.80"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_directory_sign_in_nobody_finished_goes_and_one_under_way_stays() {
    let fixture = Fixture::new().await;
    fixture.state.stop_cleanup();
    let pool = &fixture.db.pool;
    for (name, ago) in [("left", "3 minutes"), ("asking", "10 seconds")] {
        sqlx::query(
            "INSERT INTO directory_sign_ins (tenant_id, user_name, client_address, started_at) \
             VALUES ($1, $2, '192.0.2.77', now() - $3::interval)",
        )
        .bind(TENANT)
        .bind(name)
        .bind(ago)
        .execute(pool)
        .await
        .unwrap();
    }
    run_cleanup(&fixture.pool, &CleanupConfig::default()).await.unwrap();
    let left = sqlx::query_scalar("SELECT user_name::text FROM directory_sign_ins");
    let names: Vec<String> = left.fetch_all(pool).await.unwrap();
    assert_eq!(names, ["asking"]);
    fixture.finish().await;
}
