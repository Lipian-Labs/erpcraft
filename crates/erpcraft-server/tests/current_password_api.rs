// SPDX-License-Identifier: AGPL-3.0-only
//! The current password of users changing their own, against a real Postgres, counted as a
//! sign-in counts a password: wrong ones counted as failed sign-ins from the client's address
//! until sign-in is locked, a wrong one from an address at its sign-in rate limit refused as a
//! sign-in from there is (and recorded as refused), a replayed change answered again with no
//! failure recorded though its current password is now the old one, and a key that answered a
//! different write not taken for a replay (the check runs and counts a wrong password), and a
//! wrong one answered and counted by a server whose pool has one connection (the second look at
//! the key runs on the check's own connection). Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::num::NonZeroU32;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use erpcraft_auth::limits::{ACCOUNT_MAX_FAILURES, ADDRESS_MAX_FAILURES};
use erpcraft_server::{Config, PoolSettings, REPLAYED_HEADER};
use serde_json::json;

use common::{CLIENT, Fixture, PASSWORD, Reply, TENANT, TENANT_NAME, request};

const USERS: &str = "/api/v1/users";
const SIGN_IN: &str = "/api/v1/auth/sign-in";
const SYSTEM_MANAGER: &str = "System Manager";
/// A password that meets the policy, for the changes.
const NEW_PASSWORD: &str = "a new password, long enough too";
/// A current password that is no one's.
const WRONG_PASSWORD: &str = "not the password at all";

async fn sign_in(fixture: &Fixture, (email, password): (&str, &str)) -> Reply {
    let body = json!({ "tenant": TENANT_NAME, "email": email, "password": password });
    fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await
}

/// The tenant's security events.
async fn security_events(fixture: &Fixture) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM security_events WHERE tenant_id = $1")
        .bind(TENANT)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap()
}

/// The outcomes of the sign-in attempts recorded for `email`, in order.
async fn outcomes(fixture: &Fixture, email: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT outcome::text FROM sign_in_attempts \
          WHERE tenant_id = $1 AND email = $2 ORDER BY id",
    )
    .bind(TENANT)
    .bind(email)
    .fetch_all(&fixture.db.pool)
    .await
    .unwrap()
}

/// Puts the client's address at its sign-in rate limit: as many failed attempts from it, on
/// emails nobody has, as the limit allows, recorded now through the owner's connection.
async fn rate_limit_the_client(fixture: &Fixture) {
    sqlx::query(
        "INSERT INTO sign_in_attempts (tenant_id, attempted_at, email, client_address, outcome) \
         SELECT $1, now(), 'guess-' || n || '@example.com', $2::inet, 'failed' \
           FROM generate_series(1, $3) AS n",
    )
    .bind(TENANT)
    .bind(CLIENT.ip().to_string())
    .bind(i32::try_from(ADDRESS_MAX_FAILURES).unwrap())
    .execute(&fixture.db.pool)
    .await
    .unwrap();
}

/// The failed sign-in attempts recorded for `email`, with the address each came from.
async fn failed_attempts(fixture: &Fixture, email: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT host(client_address) FROM sign_in_attempts \
          WHERE tenant_id = $1 AND email = $2 AND outcome = 'failed' ORDER BY id",
    )
    .bind(TENANT)
    .bind(email)
    .fetch_all(&fixture.db.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn wrong_current_passwords_count_as_failed_sign_ins_and_lock_the_account() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": WRONG_PASSWORD });
    let path = "/api/v1/users/ana@example.com/password";

    for attempt in 0..ACCOUNT_MAX_FAILURES {
        let key = format!("guess-{attempt}");
        let refused = fixture.write(&ana, (Method::PUT, path), (Some(&body), &key)).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{refused:?}");
    }

    let client = CLIENT.ip().to_string();
    let expected = vec![client; usize::try_from(ACCOUNT_MAX_FAILURES).unwrap()];
    assert_eq!(failed_attempts(&fixture, "ana@example.com").await, expected);
    let locked = sign_in(&fixture, ("ana@example.com", PASSWORD)).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS, "{locked:?}");
    assert_eq!(locked.code(), Some("RATE_LIMITED"));
    assert_eq!(security_events(&fixture).await, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn a_wrong_current_password_from_a_rate_limited_address_is_refused_as_a_sign_in_from_it() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    rate_limit_the_client(&fixture).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": WRONG_PASSWORD });
    let path = "/api/v1/users/ana@example.com/password";

    let refused = fixture.write(&ana, (Method::PUT, path), (Some(&body), "limited")).await;

    let at_sign_in = sign_in(&fixture, ("ana@example.com", WRONG_PASSWORD)).await;
    assert_eq!(at_sign_in.status, StatusCode::TOO_MANY_REQUESTS, "{at_sign_in:?}");
    assert_eq!(at_sign_in.code(), Some("RATE_LIMITED"));
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS, "{refused:?}");
    assert_eq!(refused.code(), Some("RATE_LIMITED"));
    // Recorded as refused, as the sign-in is, and not as a failure.
    assert_eq!(outcomes(&fixture, "ana@example.com").await, ["refused", "refused"]);
    assert_eq!(security_events(&fixture).await, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn a_replayed_password_change_answers_again_and_records_no_failure() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": PASSWORD });
    let path = "/api/v1/users/ana@example.com/password";
    let changed = fixture.write(&ana, (Method::PUT, path), (Some(&body), "change")).await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{changed:?}");

    // Its current password is the old one now, which a check would refuse (Ana's API key, which
    // the requests send, outlives the change).
    let replayed = fixture.write(&ana, (Method::PUT, path), (Some(&body), "change")).await;

    assert_eq!(replayed.status, StatusCode::NO_CONTENT, "{replayed:?}");
    assert_eq!(replayed.header(REPLAYED_HEADER), Some("true"), "{replayed:?}");
    assert!(failed_attempts(&fixture, "ana@example.com").await.is_empty());
    let new = sign_in(&fixture, ("ana@example.com", NEW_PASSWORD)).await;
    assert_eq!(new.status, StatusCode::OK, "{new:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_key_that_answered_another_write_is_no_replay_and_the_check_still_counts() {
    let fixture = Fixture::new().await;
    let admin = fixture.user("admin@example.com", &[SYSTEM_MANAGER]).await;
    let bea = json!({ "email": "bea@example.com", "full_name": "Bea Ruiz", "password": null });
    let created = fixture.write(&admin, (Method::POST, USERS), (Some(&bea), "shared")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let body = json!({ "password": NEW_PASSWORD, "current_password": WRONG_PASSWORD });
    let path = "/api/v1/users/admin@example.com/password";

    let refused = fixture.write(&admin, (Method::PUT, path), (Some(&body), "shared")).await;

    assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{refused:?}");
    assert_eq!(refused.header(REPLAYED_HEADER), None);
    let failed = failed_attempts(&fixture, "admin@example.com").await;
    assert_eq!(failed, [CLIENT.ip().to_string()]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_wrong_current_password_is_answered_and_counted_with_a_pool_of_one_connection() {
    // A second connection would wait out the acquire time-out and fail the request.
    let settings = PoolSettings {
        max_connections: NonZeroU32::MIN,
        acquire_timeout: Duration::from_secs(3),
        ..PoolSettings::default()
    };
    let fixture = Fixture::with_pool(Config::default(), settings).await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": WRONG_PASSWORD });
    let path = "/api/v1/users/ana@example.com/password";

    let refused = fixture.write(&ana, (Method::PUT, path), (Some(&body), "one-connection")).await;

    assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{refused:?}");
    let failed = failed_attempts(&fixture, "ana@example.com").await;
    assert_eq!(failed, [CLIENT.ip().to_string()]);
    fixture.finish().await;
}
