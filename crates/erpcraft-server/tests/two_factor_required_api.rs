// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's rule that requires two-factor sign-in, against a real Postgres, through the router:
//! by default nothing changes; under `everyone` a person whose factor is off, with a session
//! older than the rule too, is refused every route as `403 SECOND_FACTOR_SETUP_REQUIRED` but the
//! five two-factor routes, signing out and refreshing, until the factor is on; `administrators`
//! holds a System Manager and not a plain user; an API key is not held to it; turning the factor
//! off is refused with `409 CONFLICT` while covered and works once the rule is `nobody`; another
//! tenant's rule touches nobody here. Built only with `--features postgres-tests`.
//!
//! The rule is set as the tables' owner, as `erpcraft-admin two-factor-sign-in require` sets it.
//! Someone who signs in only through an OpenID Connect provider is not covered: erpcraft-db's
//! `tests/two_factor_required.rs` shows it, with the provider fixture this binary does not have.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/totp.rs"]
mod totp;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use erpcraft_auth::clock::{Clock, SystemClock, Timestamp};
use erpcraft_auth::{AuthService, TenantId, TwoFactorRule};
use erpcraft_server::{Config, SignInConfig, TENANT_HEADER};
use serde_json::{Value, json};
use tempfile::TempDir;

use common::db::{OTHER_TENANT, add_other_tenant, begin_for};
use common::{Fixture, PASSWORD, Reply, TENANT, User, request, tenant_header};
use totp::{base32_decode, totp};

const SIGN_IN: &str = "/api/v1/auth/sign-in";
const REFRESH: &str = "/api/v1/auth/refresh";
const SIGN_OUT: &str = "/api/v1/auth/sign-out";
const STATUS: &str = "/api/v1/two-factor";
const SETUP: &str = "/api/v1/two-factor/setup";
const CONFIRM: &str = "/api/v1/two-factor/confirm";
const RECOVERY_CODES: &str = "/api/v1/two-factor/recovery-codes";
const DISABLE: &str = "/api/v1/two-factor/disable";
const USD: &str = "/api/v1/currencies/USD";
const USERS: &str = "/api/v1/users";

/// The key's file in the folder of secrets, and the key.
const KEY_FILE: &str = "two-factor-key";
const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// The other tenant's name (erpcraft-db's `add_other_tenant`).
const OTHER_TENANT_NAME: &str = "Other";

/// A TOTP step, in microseconds, and how far into one the clock starts.
const STEP_MICROS: i64 = 30_000_000;
const INTO_STEP_MICROS: i64 = 10_000_000;

/// What a person who must turn the factor on first is told.
const SETUP_REQUIRED_MESSAGE: &str =
    "Your organisation requires two-factor sign-in. Turn it on to continue.";

/// The refusal of a person who must turn the factor on first.
const SETUP_REQUIRED: (StatusCode, Option<&str>) =
    (StatusCode::FORBIDDEN, Some("SECOND_FACTOR_SETUP_REQUIRED"));

/// The app's clock: a time the test moves a step at a time, so a code is never reused.
struct StepClock(AtomicI64);

impl StepClock {
    fn new() -> Arc<Self> {
        let now = SystemClock.now().unix_micros();
        let step_start = now.checked_div(STEP_MICROS).unwrap().checked_mul(STEP_MICROS).unwrap();
        Arc::new(Self(AtomicI64::new(step_start.checked_add(INTO_STEP_MICROS).unwrap())))
    }

    fn step(&self) -> u64 {
        let micros = u64::try_from(self.0.load(Ordering::SeqCst)).unwrap();
        micros.checked_div(u64::try_from(STEP_MICROS).unwrap()).unwrap()
    }

    fn next_step(&self) {
        self.0.fetch_add(STEP_MICROS, Ordering::SeqCst);
    }
}

impl Clock for StepClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_micros(self.0.load(Ordering::SeqCst))
    }
}

/// The app with the key in its folder of secrets, a step clock, and the tables' owner's service.
struct Stage {
    fixture: Fixture,
    clock: Arc<StepClock>,
    owner: AuthService,
    _secrets: TempDir,
}

impl Stage {
    async fn new() -> Self {
        let secrets = tempfile::tempdir().expect("a folder for the secrets");
        std::fs::write(secrets.path().join(KEY_FILE), format!("{KEY}\n")).expect("write the key");
        let clock = StepClock::new();
        let sign_in = SignInConfig { public_url: None, secrets_dir: Some(secrets.path().into()) };
        let config = Config { sign_in, ..Config::default() };
        let fixture = Fixture::with_clock(config, Arc::clone(&clock) as Arc<dyn Clock>).await;
        let owner = AuthService::new(fixture.db.pool.clone(), Arc::new(SystemClock)).unwrap();
        Self { fixture, clock, owner, _secrets: secrets }
    }

    async fn finish(self) {
        self.fixture.finish().await;
    }

    /// Sets tenant `tenant`'s rule as the tables' owner.
    async fn require(&self, (tenant, rule): (i64, TwoFactorRule)) {
        let mut tx = begin_for(&self.fixture.db.pool, tenant).await;
        self.owner.set_two_factor_rule_on(&mut tx, (TenantId(tenant), rule)).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// A password sign-in of `user`, with no code: the whole answer.
    async fn sign_in(&self, user: &User) -> Reply {
        let body = json!({ "tenant": user.tenant_name, "email": user.email, "password": PASSWORD });
        self.fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await
    }

    /// `user` speaking with a session of their own.
    async fn session(&self, user: &User) -> (User, String) {
        let reply = self.sign_in(user).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        let access = reply.body["data"]["access_token"].as_str().unwrap();
        let refresh = reply.body["data"]["refresh_token"].as_str().unwrap().to_owned();
        (User { api_key: access.to_owned(), ..user.clone() }, refresh)
    }

    async fn get(&self, session: &User, path: &str) -> Reply {
        self.fixture.call(session, (Method::GET, path), None).await
    }

    async fn post(&self, session: &User, path: &str, body: &Value) -> Reply {
        self.fixture.call(session, (Method::POST, path), Some(body)).await
    }

    /// Sets the factor up and confirms it as `session`; the secret. Moves the clock on a step.
    async fn turn_on(&self, session: &User) -> Vec<u8> {
        let setup = self.post(session, SETUP, &json!({ "current_password": PASSWORD })).await;
        assert_eq!(setup.status, StatusCode::OK, "{setup:?}");
        let secret = base32_decode(setup.body["data"]["secret"].as_str().unwrap());
        let code = json!({ "code": totp(&secret, self.clock.step(), 6) });
        let confirmed = self.post(session, CONFIRM, &code).await;
        assert_eq!(confirmed.status, StatusCode::OK, "{confirmed:?}");
        self.clock.next_step();
        secret
    }

    /// The code of `secret` now.
    fn code(&self, secret: &[u8]) -> Value {
        json!({ "code": totp(secret, self.clock.step(), 6) })
    }
}

fn status_and_code(reply: &Reply) -> (StatusCode, Option<&str>) {
    (reply.status, reply.code())
}

fn refresh_request(refresh_token: &str) -> Request<Body> {
    let body = json!({ "refresh_token": refresh_token });
    Request::builder()
        .method(Method::POST)
        .uri(REFRESH)
        .header(TENANT_HEADER, tenant_header())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap()
}

#[tokio::test]
async fn by_default_nobody_is_held_and_the_status_says_not_required() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &["System Manager"]).await;
    let (session, _) = stage.session(&user).await;
    let read = stage.get(&session, USD).await;
    let status = stage.get(&session, STATUS).await;
    stage.finish().await;

    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    assert_eq!(status.body["data"]["is_required"], false, "{status:?}");
}

#[tokio::test]
async fn everyone_holds_an_older_session_to_the_two_factor_routes_until_the_factor_is_on() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let (older, _) = stage.session(&user).await;
    stage.require((TENANT, TwoFactorRule::Everyone)).await;

    let read = stage.get(&older, USD).await;
    let users = stage.get(&older, USERS).await;
    let status = stage.get(&older, STATUS).await;
    let codes = stage.post(&older, RECOVERY_CODES, &json!({ "code": "123456" })).await;
    let secret = stage.turn_on(&older).await;
    let after = stage.get(&older, USD).await;
    let status_after = stage.get(&older, STATUS).await;
    stage.finish().await;

    assert_eq!(status_and_code(&read), SETUP_REQUIRED, "{read:?}");
    assert_eq!(read.body["error"]["message"], SETUP_REQUIRED_MESSAGE);
    assert_eq!(status_and_code(&users), SETUP_REQUIRED, "{users:?}");
    assert_eq!(status.status, StatusCode::OK, "{status:?}");
    assert_eq!(status.body["data"]["is_required"], true);
    assert_eq!(status.body["data"]["is_on"], false);
    // Open, and refused by the route itself: there is no factor yet to replace codes of.
    assert_eq!(status_and_code(&codes), (StatusCode::CONFLICT, Some("CONFLICT")), "{codes:?}");
    assert_eq!(secret.len(), 20);
    assert_eq!(after.status, StatusCode::OK, "{after:?}");
    assert_eq!(status_after.body["data"]["is_required"], true);
    assert_eq!(status_after.body["data"]["is_on"], true);
}

#[tokio::test]
async fn a_held_session_can_still_sign_in_refresh_and_sign_out() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    stage.require((TENANT, TwoFactorRule::Everyone)).await;

    let (session, refresh) = stage.session(&user).await;
    let refreshed = stage.fixture.send(refresh_request(&refresh)).await;
    let new_access = refreshed.body["data"]["access_token"].as_str().unwrap_or("").to_owned();
    let renewed = User { api_key: new_access, ..session.clone() };
    let still_held = stage.get(&renewed, USD).await;
    let out = stage.fixture.send(request(Some(&renewed), (Method::POST, SIGN_OUT), (None, None)));
    let out = out.await;
    stage.finish().await;

    assert_eq!(refreshed.status, StatusCode::OK, "{refreshed:?}");
    assert_eq!(status_and_code(&still_held), SETUP_REQUIRED, "{still_held:?}");
    assert_eq!(out.status, StatusCode::NO_CONTENT, "{out:?}");
}

#[tokio::test]
async fn administrators_holds_a_system_manager_and_not_a_plain_user() {
    let stage = Stage::new().await;
    let manager = stage.fixture.user("ana@example.com", &["System Manager"]).await;
    let plain = stage.fixture.user("ben@example.com", &[]).await;
    stage.require((TENANT, TwoFactorRule::Administrators)).await;
    let (manager_session, _) = stage.session(&manager).await;
    let (plain_session, _) = stage.session(&plain).await;

    let held = stage.get(&manager_session, USD).await;
    let free = stage.get(&plain_session, USD).await;
    let plain_status = stage.get(&plain_session, STATUS).await;
    stage.finish().await;

    assert_eq!(status_and_code(&held), SETUP_REQUIRED, "{held:?}");
    assert_eq!(free.status, StatusCode::OK, "{free:?}");
    assert_eq!(plain_status.body["data"]["is_required"], false);
}

#[tokio::test]
async fn an_api_key_is_not_held_to_the_rule() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &["System Manager"]).await;
    stage.require((TENANT, TwoFactorRule::Everyone)).await;
    // The fixture's users speak with their API key.
    let read = stage.get(&user, USD).await;
    stage.finish().await;

    assert_eq!(read.status, StatusCode::OK, "{read:?}");
}

#[tokio::test]
async fn turning_it_off_is_refused_while_required_and_works_once_the_rule_is_nobody() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let (session, _) = stage.session(&user).await;
    let secret = stage.turn_on(&session).await;
    stage.require((TENANT, TwoFactorRule::Everyone)).await;

    let refused = stage.post(&session, DISABLE, &stage.code(&secret)).await;
    let still_on = stage.get(&session, STATUS).await;
    stage.require((TENANT, TwoFactorRule::Nobody)).await;
    let off = stage.post(&session, DISABLE, &stage.code(&secret)).await;
    let status = stage.get(&session, STATUS).await;
    stage.finish().await;

    assert_eq!(status_and_code(&refused), (StatusCode::CONFLICT, Some("CONFLICT")), "{refused:?}");
    let message = refused.body["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("organisation requires"), "{message}");
    assert_eq!(still_on.body["data"]["is_on"], true);
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{off:?}");
    assert_eq!(status.body["data"]["is_on"], false);
    assert_eq!(status.body["data"]["is_required"], false);
}

#[tokio::test]
async fn another_tenants_rule_holds_nobody_here() {
    let stage = Stage::new().await;
    add_other_tenant(&stage.fixture.db).await;
    let ours = stage.fixture.user("ana@example.com", &[]).await;
    let theirs = stage.fixture.user_in((OTHER_TENANT, OTHER_TENANT_NAME), ("ben@example.com", &[]));
    let theirs = theirs.await;
    stage.require((OTHER_TENANT, TwoFactorRule::Everyone)).await;
    let (our_session, _) = stage.session(&ours).await;
    let (their_session, _) = stage.session(&theirs).await;

    let free = stage.get(&our_session, USD).await;
    let held = stage.get(&their_session, USD).await;
    stage.finish().await;

    assert_eq!(free.status, StatusCode::OK, "{free:?}");
    assert_eq!(status_and_code(&held), SETUP_REQUIRED, "{held:?}");
}
