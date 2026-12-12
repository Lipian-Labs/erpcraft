// SPDX-License-Identifier: AGPL-3.0-only
//! The user administration routes against a real Postgres: create (201 with `Location` and the
//! user as the record routes read them, signing in with the password given, a bad email, a
//! taken email, a caller without Create, a caller with Create but not Read, a replay by
//! idempotency key), set a password (one's own with the current one, a wrong or missing current
//! one, an administrator's reset without one, someone else's without the right), disable
//! (sessions revoked, twice is fine, a manager disabling themself), no password in a response,
//! the audit log, the idempotency table or the security events, one security event per password
//! set (a change, a reset), wrong current passwords counted as failed sign-ins until sign-in
//! is locked, a rate-limited address refused as at sign-in, and a replayed change recording no
//! failure. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use axum::http::{Method, StatusCode};
use erpcraft_auth::limits::{ACCOUNT_MAX_FAILURES, ADDRESS_MAX_FAILURES};
use erpcraft_server::REPLAYED_HEADER;
use serde_json::{Value, json};

use common::{CLIENT, Fixture, PASSWORD, Reply, TENANT, TENANT_NAME, User, request};

const USERS: &str = "/api/v1/users";
const SIGN_IN: &str = "/api/v1/auth/sign-in";
const USD: &str = "/api/v1/currencies/USD";
const SYSTEM_MANAGER: &str = "System Manager";
/// A new user's first password: 12 characters or more, as the policy asks.
const FIRST_PASSWORD: &str = "a first password, long enough";
/// A password set later.
const NEW_PASSWORD: &str = "a new password, long enough too";

/// The body of a new user named `email` with `password`.
fn new_user(email: &str, password: Option<&str>) -> Value {
    json!({ "email": email, "full_name": "Bea Ruiz", "password": password })
}

/// `user` speaking with `token` instead of their API key.
fn with_token(user: &User, token: &str) -> User {
    User { api_key: token.to_owned(), ..user.clone() }
}

/// Signs in as `email` with `password`.
async fn sign_in(fixture: &Fixture, (email, password): (&str, &str)) -> Reply {
    let body = json!({ "tenant": TENANT_NAME, "email": email, "password": password });
    fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await
}

/// A user with the System Manager role, who may create, read and write users.
async fn admin(fixture: &Fixture) -> User {
    fixture.user("admin@example.com", &[SYSTEM_MANAGER]).await
}

/// Makes role `role_name` whose one right on users is Create (no Read, no Write), through the
/// owner's connection: the application role may not write roles or rules.
async fn create_only_role(fixture: &Fixture, role_name: &str) {
    sqlx::query("INSERT INTO \"role\" (tenant_id, name, role_name) VALUES ($1, $2, $2)")
        .bind(TENANT)
        .bind(role_name)
        .execute(&fixture.db.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO permission_rule \
           (tenant_id, name, \"role\", record_type, \"read\", \"write\", \"create\", \"export\") \
         SELECT $1, 'create-only-users', id, 'user', false, false, true, false \
           FROM \"role\" WHERE tenant_id = $1 AND role_name = $2",
    )
    .bind(TENANT)
    .bind(role_name)
    .execute(&fixture.db.pool)
    .await
    .unwrap();
}

/// Users of the tenant with `email`.
async fn users_named(fixture: &Fixture, email: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM \"user\" WHERE tenant_id = $1 AND email = $2")
        .bind(TENANT)
        .bind(email)
        .fetch_one(&fixture.db.pool)
        .await
        .unwrap()
}

/// The audit rows of user `email`, by operation, as text.
async fn audit_rows(fixture: &Fixture, email: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT a.operation, a.changes::text FROM audit_log AS a \
           JOIN \"user\" AS u ON u.tenant_id = a.tenant_id AND u.id = a.record_id \
          WHERE a.tenant_id = $1 AND a.record_type = 'user' AND u.email = $2 ORDER BY a.id",
    )
    .bind(TENANT)
    .bind(email)
    .fetch_all(&fixture.db.pool)
    .await
    .unwrap()
}

/// The tenant's security events, in order: event, user, actor.
async fn security_events(fixture: &Fixture) -> Vec<(String, i64, i64)> {
    sqlx::query_as(
        "SELECT event, user_id, actor_user_id FROM security_events \
          WHERE tenant_id = $1 ORDER BY id",
    )
    .bind(TENANT)
    .fetch_all(&fixture.db.pool)
    .await
    .unwrap()
}

/// Every security event row, whole, as text: for searching for what must never be there.
async fn security_events_text(fixture: &Fixture) -> String {
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT row_to_json(e)::text FROM security_events AS e ORDER BY id")
            .fetch_all(&fixture.db.pool)
            .await
            .unwrap();
    rows.join("\n")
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
async fn a_created_user_is_answered_as_read_and_signs_in_with_the_password_given() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    let body = new_user(" Bea@Example.COM ", Some(FIRST_PASSWORD));

    let created = fixture.write(&admin, (Method::POST, USERS), (Some(&body), "create-bea")).await;

    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    assert_eq!(created.header("location"), Some("/api/v1/users/bea%40example.com"));
    let data = &created.body["data"];
    assert_eq!(data["name"], "bea@example.com");
    assert_eq!(data["email"], "bea@example.com");
    assert_eq!(data["full_name"], "Bea Ruiz");
    assert_eq!(data["enabled"], true);
    assert_eq!(data["user_type"], "Staff");
    assert_eq!((&data["language"], &data["time_zone"]), (&Value::Null, &Value::Null));
    let read = fixture.call(&admin, (Method::GET, "/api/v1/users/bea%40example.com"), None).await;
    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    assert_eq!(&read.body["data"], data);
    let signed_in = sign_in(&fixture, ("bea@example.com", FIRST_PASSWORD)).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{signed_in:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_bad_email_is_refused_naming_the_field() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    let body = new_user("not an address", None);

    let refused = fixture.write(&admin, (Method::POST, USERS), (Some(&body), "bad-email")).await;

    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{refused:?}");
    assert_eq!(refused.code(), Some("VALIDATION_FAILED"));
    assert_eq!(refused.body["error"]["details"][0]["field"], "email");
    assert_eq!(users_named(&fixture, "not an address").await, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn an_email_another_user_has_is_a_conflict() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    fixture.user("bea@example.com", &[]).await;
    let body = new_user("BEA@example.com", None);

    let refused = fixture.write(&admin, (Method::POST, USERS), (Some(&body), "taken")).await;

    assert_eq!(refused.status, StatusCode::CONFLICT, "{refused:?}");
    assert_eq!(refused.code(), Some("CONFLICT"));
    assert_eq!(users_named(&fixture, "bea@example.com").await, 1);
    fixture.finish().await;
}

#[tokio::test]
async fn a_caller_without_create_is_refused() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = new_user("bea@example.com", Some(FIRST_PASSWORD));

    let refused = fixture.write(&ana, (Method::POST, USERS), (Some(&body), "no-right")).await;

    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{refused:?}");
    assert_eq!(refused.code(), Some("FORBIDDEN"));
    assert_eq!(users_named(&fixture, "bea@example.com").await, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn a_caller_with_create_but_not_read_gets_the_created_user() {
    let fixture = Fixture::new().await;
    create_only_role(&fixture, "User Creator").await;
    let clerk = fixture.user("clerk@example.com", &["User Creator"]).await;
    let body = new_user("bea@example.com", None);

    let created = fixture.write(&clerk, (Method::POST, USERS), (Some(&body), "no-read")).await;

    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    assert_eq!(created.body["data"]["name"], "bea@example.com");
    assert_eq!(created.body["data"]["full_name"], "Bea Ruiz");
    let read = fixture.call(&clerk, (Method::GET, "/api/v1/users/bea%40example.com"), None).await;
    // A record the caller may not read is answered as a missing one.
    assert_eq!(read.status, StatusCode::NOT_FOUND, "the clerk may not read users: {read:?}");
    let operations: Vec<String> =
        audit_rows(&fixture, "bea@example.com").await.into_iter().map(|(op, _)| op).collect();
    assert_eq!(operations, ["create"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_sets_their_own_password_with_the_current_one_and_the_old_one_stops_working() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": PASSWORD });
    let path = "/api/v1/users/ana@example.com/password";

    let set = fixture.write(&ana, (Method::PUT, path), (Some(&body), "own-password")).await;

    assert_eq!(set.status, StatusCode::NO_CONTENT, "{set:?}");
    assert_eq!(set.body, Value::Null);
    let old = sign_in(&fixture, ("ana@example.com", PASSWORD)).await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED, "{old:?}");
    let new = sign_in(&fixture, ("ana@example.com", NEW_PASSWORD)).await;
    assert_eq!(new.status, StatusCode::OK, "{new:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_wrong_current_password_is_refused_as_at_sign_in_and_changes_nothing() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": "not the password at all" });
    let path = "/api/v1/users/ana@example.com/password";

    let refused = fixture.write(&ana, (Method::PUT, path), (Some(&body), "wrong-current")).await;

    assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{refused:?}");
    assert_eq!(refused.code(), Some("UNAUTHENTICATED"));
    let at_sign_in = sign_in(&fixture, ("ana@example.com", "not the password at all")).await;
    assert_eq!(refused.body["error"], at_sign_in.body["error"]);
    let old = sign_in(&fixture, ("ana@example.com", PASSWORD)).await;
    assert_eq!(old.status, StatusCode::OK, "{old:?}");
    let new = sign_in(&fixture, ("ana@example.com", NEW_PASSWORD)).await;
    assert_eq!(new.status, StatusCode::UNAUTHORIZED, "{new:?}");
    assert!(security_events(&fixture).await.is_empty());
    assert!(audit_rows(&fixture, "ana@example.com").await.is_empty());
    fixture.finish().await;
}

#[tokio::test]
async fn a_password_change_leaves_one_security_event_and_no_secret() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": PASSWORD });
    let path = "/api/v1/users/ana@example.com/password";

    let set = fixture.write(&ana, (Method::PUT, path), (Some(&body), "own-event")).await;
    let again = fixture.write(&ana, (Method::PUT, path), (Some(&body), "own-event")).await;

    assert_eq!(set.status, StatusCode::NO_CONTENT, "{set:?}");
    assert_eq!(again.header(REPLAYED_HEADER), Some("true"), "{again:?}");
    let ana_id = ana.principal.user_id.0;
    let changed = ("password_changed".to_owned(), ana_id, ana_id);
    assert_eq!(security_events(&fixture).await, [changed], "one row, the replay wrote none");
    let stored = security_events_text(&fixture).await;
    for secret in [NEW_PASSWORD, PASSWORD, "$argon2"] {
        assert!(!stored.contains(secret), "{secret} in {stored}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn an_administrators_reset_is_recorded_as_a_reset_by_them() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    let bea = fixture.user("bea@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD });
    let path = "/api/v1/users/bea@example.com/password";

    let reset = fixture.write(&admin, (Method::PUT, path), (Some(&body), "reset-event")).await;

    assert_eq!(reset.status, StatusCode::NO_CONTENT, "{reset:?}");
    let (bea_id, admin_id) = (bea.principal.user_id.0, admin.principal.user_id.0);
    let expected = ("password_reset".to_owned(), bea_id, admin_id);
    assert_eq!(security_events(&fixture).await, [expected]);
    let stored = security_events_text(&fixture).await;
    assert!(!stored.contains(NEW_PASSWORD) && !stored.contains("$argon2"), "{stored}");
    fixture.finish().await;
}

#[tokio::test]
async fn wrong_current_passwords_count_as_failed_sign_ins_and_lock_the_account() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": "not the password at all" });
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
    assert!(security_events(&fixture).await.is_empty());
    fixture.finish().await;
}

#[tokio::test]
async fn a_wrong_current_password_from_a_rate_limited_address_is_refused_as_a_sign_in_from_it() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    rate_limit_the_client(&fixture).await;
    let body = json!({ "password": NEW_PASSWORD, "current_password": "not the password at all" });
    let path = "/api/v1/users/ana@example.com/password";

    let refused = fixture.write(&ana, (Method::PUT, path), (Some(&body), "limited")).await;

    let at_sign_in = sign_in(&fixture, ("ana@example.com", "not the password at all")).await;
    assert_eq!(at_sign_in.status, StatusCode::TOO_MANY_REQUESTS, "{at_sign_in:?}");
    assert_eq!(refused.status, at_sign_in.status, "{refused:?}");
    assert_eq!(refused.body["error"]["code"], at_sign_in.body["error"]["code"]);
    // Recorded as refused, as the sign-in is, and not as a failure.
    assert_eq!(outcomes(&fixture, "ana@example.com").await, ["refused", "refused"]);
    assert!(security_events(&fixture).await.is_empty());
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
async fn an_account_locked_by_failed_sign_ins_cannot_change_its_own_password() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    // One more failure than the lockout allows: the account is locked.
    for _ in 0..6 {
        sign_in(&fixture, ("ana@example.com", "not the password at all")).await;
    }
    let locked = sign_in(&fixture, ("ana@example.com", PASSWORD)).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS, "{locked:?}");
    let body = json!({ "password": NEW_PASSWORD, "current_password": PASSWORD });
    let path = "/api/v1/users/ana@example.com/password";

    let refused = fixture.write(&ana, (Method::PUT, path), (Some(&body), "locked")).await;

    // Refused as the sign-in is, though the current password given is right.
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS, "{refused:?}");
    assert_eq!(refused.body["error"]["code"], locked.body["error"]["code"]);
    fixture.finish().await;
}

#[tokio::test]
async fn ones_own_password_needs_the_current_one_even_with_write_on_oneself() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    let admin = admin(&fixture).await;
    let body = json!({ "password": NEW_PASSWORD });
    // Ana has no rights on users; the administrator has Write on every user, themself included.
    let cases = [
        (&ana, "/api/v1/users/ana@example.com/password", "ana-without"),
        (&admin, "/api/v1/users/admin@example.com/password", "admin-without"),
    ];

    for (user, path, key) in cases {
        let refused = fixture.write(user, (Method::PUT, path), (Some(&body), key)).await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{refused:?}");
        assert_eq!(refused.code(), Some("VALIDATION_FAILED"));
        assert_eq!(refused.body["error"]["details"][0]["field"], "current_password");
        let old = sign_in(&fixture, (user.email.as_str(), PASSWORD)).await;
        assert_eq!(old.status, StatusCode::OK, "{old:?}");
    }
    fixture.finish().await;
}

#[tokio::test]
async fn an_administrators_reset_needs_no_current_password() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    fixture.user("bea@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD });
    let path = "/api/v1/users/bea@example.com/password";

    let reset = fixture.write(&admin, (Method::PUT, path), (Some(&body), "reset")).await;

    assert_eq!(reset.status, StatusCode::NO_CONTENT, "{reset:?}");
    let old = sign_in(&fixture, ("bea@example.com", PASSWORD)).await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED, "{old:?}");
    let new = sign_in(&fixture, ("bea@example.com", NEW_PASSWORD)).await;
    assert_eq!(new.status, StatusCode::OK, "{new:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn setting_someone_elses_password_without_write_is_refused_as_if_they_were_missing() {
    let fixture = Fixture::new().await;
    let ana = fixture.user("ana@example.com", &[]).await;
    fixture.user("bea@example.com", &[]).await;
    let body = json!({ "password": NEW_PASSWORD });
    let path = "/api/v1/users/bea@example.com/password";

    let refused = fixture.write(&ana, (Method::PUT, path), (Some(&body), "other-password")).await;

    // Ana may not read users at all, so Bea is answered as missing, as `nobody` is.
    assert_eq!(refused.status, StatusCode::NOT_FOUND, "{refused:?}");
    let nobody = "/api/v1/users/nobody@example.com/password";
    let missing = fixture.write(&ana, (Method::PUT, nobody), (Some(&body), "nobody")).await;
    assert_eq!(refused.body["error"], missing.body["error"]);
    let still = sign_in(&fixture, ("bea@example.com", PASSWORD)).await;
    assert_eq!(still.status, StatusCode::OK, "{still:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn disabling_revokes_the_users_sessions_and_disabling_again_is_fine() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    let bea = fixture.user("bea@example.com", &[]).await;
    let session = sign_in(&fixture, ("bea@example.com", PASSWORD)).await;
    let access = session.body["data"]["access_token"].as_str().unwrap().to_owned();
    let bea_by_token = with_token(&bea, &access);
    let before = fixture.call(&bea_by_token, (Method::GET, USD), None).await;
    assert_eq!(before.status, StatusCode::OK, "{before:?}");
    let path = "/api/v1/users/bea@example.com/disable";

    let disabled = fixture.write(&admin, (Method::POST, path), (None, "disable-1")).await;

    assert_eq!(disabled.status, StatusCode::NO_CONTENT, "{disabled:?}");
    let after = fixture.call(&bea_by_token, (Method::GET, USD), None).await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED, "{after:?}");
    let again = fixture.write(&admin, (Method::POST, path), (None, "disable-2")).await;
    assert_eq!(again.status, StatusCode::NO_CONTENT, "{again:?}");
    let read = fixture.call(&admin, (Method::GET, "/api/v1/users/bea@example.com"), None).await;
    assert_eq!(read.body["data"]["enabled"], false);
    // One change of `enabled`; the second disable changed no field and left no row.
    let operations: Vec<String> =
        audit_rows(&fixture, "bea@example.com").await.into_iter().map(|(op, _)| op).collect();
    assert_eq!(operations, ["change"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_manager_disables_themself_and_is_signed_out() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    let session = sign_in(&fixture, ("admin@example.com", PASSWORD)).await;
    let access = session.body["data"]["access_token"].as_str().unwrap().to_owned();
    let admin_by_token = with_token(&admin, &access);
    let path = "/api/v1/users/admin@example.com/disable";

    let disabled = fixture.write(&admin_by_token, (Method::POST, path), (None, "self-off")).await;

    assert_eq!(disabled.status, StatusCode::NO_CONTENT, "{disabled:?}");
    let after = fixture.call(&admin_by_token, (Method::GET, USD), None).await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED, "{after:?}");
    let rows = audit_rows(&fixture, "admin@example.com").await;
    let operations: Vec<&str> = rows.iter().map(|(op, _)| op.as_str()).collect();
    assert_eq!(operations, ["change"]);
    assert!(rows[0].1.contains("enabled"), "{rows:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn the_same_key_replays_the_create_and_makes_no_second_user() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    let body = new_user("bea@example.com", Some(FIRST_PASSWORD));

    let first = fixture.write(&admin, (Method::POST, USERS), (Some(&body), "once")).await;
    let second = fixture.write(&admin, (Method::POST, USERS), (Some(&body), "once")).await;

    assert_eq!(first.status, StatusCode::CREATED, "{first:?}");
    assert_eq!(second.status, StatusCode::CREATED, "{second:?}");
    assert_eq!(second.header(REPLAYED_HEADER), Some("true"));
    assert_eq!(second.body["data"], first.body["data"]);
    assert_eq!(second.header("location"), first.header("location"));
    assert_eq!(users_named(&fixture, "bea@example.com").await, 1);
    let other = new_user("cai@example.com", None);
    let reused = fixture.write(&admin, (Method::POST, USERS), (Some(&other), "once")).await;
    assert_eq!(reused.code(), Some("IDEMPOTENCY_KEY_REUSED"));
    fixture.finish().await;
}

#[tokio::test]
async fn no_password_reaches_a_response_the_audit_log_or_the_idempotency_table() {
    let fixture = Fixture::new().await;
    let admin = admin(&fixture).await;
    let body = new_user("bea@example.com", Some(FIRST_PASSWORD));
    let created = fixture.write(&admin, (Method::POST, USERS), (Some(&body), "secret-1")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let path = "/api/v1/users/bea@example.com/password";
    let password = json!({ "password": NEW_PASSWORD });
    let set = fixture.write(&admin, (Method::PUT, path), (Some(&password), "secret-2")).await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{set:?}");

    let response = created.body.to_string();
    assert!(!response.contains(FIRST_PASSWORD) && !response.contains("password"), "{response}");
    let rows = audit_rows(&fixture, "bea@example.com").await;
    let operations: Vec<&str> = rows.iter().map(|(op, _)| op.as_str()).collect();
    assert_eq!(operations, ["create"], "setting a password changes no field of the user");
    for (_, changes) in &rows {
        assert!(!changes.contains(FIRST_PASSWORD) && !changes.contains(NEW_PASSWORD), "{changes}");
    }
    let stored: Vec<(Option<i16>, Option<String>)> = sqlx::query_as(
        "SELECT response_status, response_body FROM api_idempotency_keys \
          WHERE idempotency_key IN ('secret-1', 'secret-2') ORDER BY idempotency_key",
    )
    .fetch_all(&fixture.db.pool)
    .await
    .unwrap();
    assert_eq!(stored.len(), 2);
    let (create_status, create_body) = &stored[0];
    assert_eq!(*create_status, Some(201));
    assert!(!create_body.as_deref().unwrap().contains(FIRST_PASSWORD));
    assert_eq!(stored[1], (Some(204), None));
    // The first password, set by the administrator at create, and the reset: two events.
    let events = security_events(&fixture).await;
    let kinds: Vec<&str> = events.iter().map(|(event, _, _)| event.as_str()).collect();
    assert_eq!(kinds, ["password_reset", "password_reset"]);
    let text = security_events_text(&fixture).await;
    for secret in [FIRST_PASSWORD, NEW_PASSWORD, "$argon2"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    fixture.finish().await;
}
