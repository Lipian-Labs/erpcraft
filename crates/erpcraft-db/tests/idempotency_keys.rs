// SPDX-License-Identifier: AGPL-3.0-only
//! The application role writes idempotency keys only through erpcraft-db's two functions
//! (#45, `migrations/20261219090000_api_idempotency_key_functions.sql`): it may not insert or
//! update the table itself, a claim takes a new or expired key and leaves a live one alone, a
//! stored response is never overwritten, the lifetime is kept between an hour and seven days,
//! and a response's `ETag` (`migrations/20261222090000_api_idempotency_response_etag.sql`) is
//! kept until the key is taken over. Rows the tests need in place (live, expired, answered) are written as the superuser,
//! with the times they need, so nothing waits on the clock. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use sqlx::{Connection, PgConnection};

use common::{INSUFFICIENT_PRIVILEGE, TENANT, TestDb, sqlstate};

/// The hash of the request a key was first claimed for.
const FIRST_HASH: [u8; 32] = [1; 32];
/// The hash of another request.
const OTHER_HASH: [u8; 32] = [2; 32];
/// A day, in seconds: erpcraft-server's default lifetime.
const DAY_SECS: i64 = 86_400;
/// The shortest lifetime the claim uses, an hour.
const MIN_LIFETIME_SECS: i64 = 3_600;
/// The longest lifetime the claim uses, seven days.
const MAX_LIFETIME_SECS: i64 = 604_800;
/// A stored response: status, body and location.
const ANSWER: (i16, &str, &str) = (201, r#"{"name":"Acme"}"#, "/api/v1/companies/Acme");

/// A key's row as the tests read it: request hash, response status, body and location, and its
/// lifetime (`expires_at - created_at`) in seconds.
type KeyRow = (Vec<u8>, Option<i16>, Option<String>, Option<String>, i64);

/// A row claimed for `hash` and answered with [`ANSWER`], for a day: what [`write_key`] writes.
fn answered_row(hash: [u8; 32]) -> KeyRow {
    let (status, body, location) = ANSWER;
    (hash.to_vec(), Some(status), Some(body.to_owned()), Some(location.to_owned()), DAY_SECS)
}

/// Creates a user of `TENANT` and returns its id.
async fn add_user(db: &TestDb) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO \"user\" (tenant_id, name, email, full_name, user_type) \
         VALUES ($1, 'ana@example.com', 'ana@example.com', 'Test User', 'Staff') RETURNING id",
    )
    .bind(TENANT)
    .fetch_one(&db.pool)
    .await
    .expect("create the user")
}

/// Writes `key` of `user` as the superuser, claimed for [`FIRST_HASH`] and answered with
/// [`ANSWER`], expiring `expires` from now (a Postgres interval, negative for an expired key),
/// created a day before that.
async fn write_key(db: &TestDb, (user, key, expires): (i64, &str, &str)) {
    let (status, body, location) = ANSWER;
    sqlx::query(
        "INSERT INTO api_idempotency_keys \
             (tenant_id, user_id, idempotency_key, request_hash, created_at, expires_at, \
              response_status, response_body, response_location) \
         VALUES ($1, $2, $3, $4, now() + $5::interval - interval '1 day', now() + $5::interval, \
                 $6, $7, $8)",
    )
    .bind(TENANT)
    .bind(user)
    .bind(key)
    .bind(FIRST_HASH.to_vec())
    .bind(expires)
    .bind(status)
    .bind(body)
    .bind(location)
    .execute(&db.pool)
    .await
    .expect("write the key");
}

/// `key` of `user`'s row, read as the superuser.
async fn read_key(db: &TestDb, (user, key): (i64, &str)) -> KeyRow {
    sqlx::query_as(
        "SELECT request_hash, response_status, response_body, response_location, \
                EXTRACT(EPOCH FROM expires_at - created_at)::bigint \
           FROM api_idempotency_keys \
          WHERE tenant_id = $1 AND user_id = $2 AND idempotency_key = $3",
    )
    .bind(TENANT)
    .bind(user)
    .bind(key)
    .fetch_one(&db.pool)
    .await
    .expect("read the key")
}

/// Claims `key` of `user` for `hash` and `lifetime_secs` on `conn`; true when it is held now.
async fn claim(
    conn: &mut PgConnection,
    (user, key, hash): (i64, &str, [u8; 32]),
    lifetime_secs: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT api_claim_idempotency_key($1, $2, $3, $4, $5)")
        .bind(TENANT)
        .bind(user)
        .bind(key)
        .bind(hash.to_vec())
        .bind(lifetime_secs)
        .fetch_one(conn)
        .await
}

/// Saves [`ANSWER`] with body `body` on `key` of `user` on `conn`; true when a row took it.
async fn save(conn: &mut PgConnection, (user, key, body): (i64, &str, &str)) -> bool {
    let (status, _, location) = ANSWER;
    sqlx::query_scalar("SELECT api_save_idempotency_response($1, $2, $3, $4, $5, $6)")
        .bind(TENANT)
        .bind(user)
        .bind(key)
        .bind(status)
        .bind(body)
        .bind(location)
        .fetch_one(conn)
        .await
        .expect("call the save function")
}

#[tokio::test]
async fn the_application_role_may_not_insert_or_update_keys() {
    let db = TestDb::new().await;
    let user = add_user(&db).await;
    write_key(&db, (user, "live", "1 day")).await;
    let mut app = db.connect_as_app().await;

    let expire = sqlx::query(
        "UPDATE api_idempotency_keys SET expires_at = now() - interval '1 day' \
          WHERE idempotency_key = 'live'",
    )
    .execute(&mut app)
    .await
    .unwrap_err();
    assert_eq!(sqlstate(&expire).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    let rewrite = sqlx::query("UPDATE api_idempotency_keys SET response_body = '{}'")
        .execute(&mut app)
        .await
        .unwrap_err();
    assert_eq!(sqlstate(&rewrite).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    let insert = sqlx::query(
        "INSERT INTO api_idempotency_keys \
             (tenant_id, user_id, idempotency_key, request_hash, created_at, expires_at) \
         VALUES ($1, $2, 'direct', $3, now(), now() + interval '1 day')",
    )
    .bind(TENANT)
    .bind(user)
    .bind(OTHER_HASH.to_vec())
    .execute(&mut app)
    .await
    .unwrap_err();
    assert_eq!(sqlstate(&insert).as_deref(), Some(INSUFFICIENT_PRIVILEGE));

    assert_eq!(read_key(&db, (user, "live")).await, answered_row(FIRST_HASH));
    drop(app);
    db.drop_db().await;
}

#[tokio::test]
async fn a_new_key_is_claimed_for_the_lifetime_asked() {
    let db = TestDb::new().await;
    let user = add_user(&db).await;
    let mut app = db.connect_as_app().await;

    assert!(claim(&mut app, (user, "new", FIRST_HASH), DAY_SECS).await.unwrap());

    let expected = (FIRST_HASH.to_vec(), None, None, None, DAY_SECS);
    assert_eq!(read_key(&db, (user, "new")).await, expected);
    drop(app);
    db.drop_db().await;
}

#[tokio::test]
async fn a_live_key_is_not_claimed_and_stays_as_it_was() {
    let db = TestDb::new().await;
    let user = add_user(&db).await;
    write_key(&db, (user, "live", "1 hour")).await;
    let mut app = db.connect_as_app().await;

    assert!(!claim(&mut app, (user, "live", OTHER_HASH), DAY_SECS).await.unwrap());

    assert_eq!(read_key(&db, (user, "live")).await, answered_row(FIRST_HASH));
    drop(app);
    db.drop_db().await;
}

#[tokio::test]
async fn an_expired_key_is_taken_over_and_its_response_cleared() {
    let db = TestDb::new().await;
    let user = add_user(&db).await;
    write_key(&db, (user, "expired", "-1 hour")).await;
    let mut app = db.connect_as_app().await;

    assert!(claim(&mut app, (user, "expired", OTHER_HASH), MIN_LIFETIME_SECS).await.unwrap());

    let expected = (OTHER_HASH.to_vec(), None, None, None, MIN_LIFETIME_SECS);
    assert_eq!(read_key(&db, (user, "expired")).await, expected);
    let live: bool = sqlx::query_scalar(
        "SELECT expires_at > now() FROM api_idempotency_keys WHERE idempotency_key = 'expired'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(live, "the taken-over key expires from the claim on, not from its old creation");
    drop(app);
    db.drop_db().await;
}

#[tokio::test]
async fn a_response_is_saved_once_and_never_overwritten() {
    let db = TestDb::new().await;
    let user = add_user(&db).await;
    write_key(&db, (user, "answered", "1 day")).await;
    let mut app = db.connect_as_app().await;

    assert!(!save(&mut app, (user, "answered", "{}")).await);
    assert_eq!(read_key(&db, (user, "answered")).await, answered_row(FIRST_HASH));

    // Claimed and answered in one transaction, as the server does: the first save takes, a
    // second finds the row answered.
    let mut tx = app.begin().await.unwrap();
    assert!(claim(&mut tx, (user, "fresh", FIRST_HASH), DAY_SECS).await.unwrap());
    assert!(save(&mut tx, (user, "fresh", ANSWER.1)).await);
    assert!(!save(&mut tx, (user, "fresh", "{}")).await);
    tx.commit().await.unwrap();
    assert_eq!(read_key(&db, (user, "fresh")).await, answered_row(FIRST_HASH));

    // A key no one claimed has no row to answer.
    assert!(!save(&mut app, (user, "unclaimed", ANSWER.1)).await);
    drop(app);
    db.drop_db().await;
}

#[tokio::test]
async fn the_lifetime_is_kept_between_an_hour_and_seven_days() {
    let db = TestDb::new().await;
    let user = add_user(&db).await;
    let mut app = db.connect_as_app().await;
    // (key, lifetime asked, lifetime given), in seconds.
    let cases = [
        ("negative", -1, MIN_LIFETIME_SECS),
        ("zero", 0, MIN_LIFETIME_SECS),
        ("under-an-hour", 3_599, MIN_LIFETIME_SECS),
        ("an-hour", 3_600, 3_600),
        ("seven-days", 604_800, 604_800),
        ("over-seven-days", 604_801, MAX_LIFETIME_SECS),
        ("largest", i64::MAX, MAX_LIFETIME_SECS),
    ];
    for (key, asked, _) in cases {
        assert!(claim(&mut app, (user, key, FIRST_HASH), asked).await.unwrap(), "{key}");
    }
    for (key, _, given) in cases {
        let (.., lifetime) = read_key(&db, (user, key)).await;
        assert_eq!(lifetime, given, "{key}");
    }
    drop(app);
    db.drop_db().await;
}

/// `key` of `user`'s stored `ETag`, read as the superuser.
async fn read_etag(db: &TestDb, (user, key): (i64, &str)) -> Option<String> {
    sqlx::query_scalar(
        "SELECT response_etag FROM api_idempotency_keys \
          WHERE tenant_id = $1 AND user_id = $2 AND idempotency_key = $3",
    )
    .bind(TENANT)
    .bind(user)
    .bind(key)
    .fetch_one(&db.pool)
    .await
    .expect("read the key's ETag")
}

#[tokio::test]
async fn a_response_keeps_its_etag_until_the_key_is_taken_over() {
    let db = TestDb::new().await;
    let user = add_user(&db).await;
    let mut app = db.connect_as_app().await;
    let (status, body, location) = ANSWER;
    let etag = "\"1765612345678901\"";

    let mut tx = app.begin().await.unwrap();
    assert!(claim(&mut tx, (user, "tagged", FIRST_HASH), DAY_SECS).await.unwrap());
    let saved: bool =
        sqlx::query_scalar("SELECT api_save_idempotency_response($1, $2, $3, $4, $5, $6, $7)")
            .bind(TENANT)
            .bind(user)
            .bind("tagged")
            .bind(status)
            .bind(body)
            .bind(location)
            .bind(etag)
            .fetch_one(&mut *tx)
            .await
            .expect("call the save function");
    assert!(saved);
    tx.commit().await.unwrap();
    assert_eq!(read_key(&db, (user, "tagged")).await, answered_row(FIRST_HASH));
    assert_eq!(read_etag(&db, (user, "tagged")).await.as_deref(), Some(etag));

    // Once expired, a claim takes the key over and clears the tag with the rest.
    sqlx::query(
        "UPDATE api_idempotency_keys \
            SET created_at = now() - interval '2 days', expires_at = now() - interval '1 day' \
          WHERE idempotency_key = 'tagged'",
    )
    .execute(&db.pool)
    .await
    .expect("expire the key");
    assert!(claim(&mut app, (user, "tagged", OTHER_HASH), DAY_SECS).await.unwrap());
    assert_eq!(read_etag(&db, (user, "tagged")).await, None);
    drop(app);
    db.drop_db().await;
}
