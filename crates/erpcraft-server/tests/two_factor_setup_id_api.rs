// SPDX-License-Identifier: AGPL-3.0-only
//! Which set-up a confirm finishes, against a real Postgres, through the router (#119): the
//! set-up's answer carries its id, a confirm that names it turns the factor on, a confirm that
//! names a set-up replaced by a newer one is refused as `409 CONFLICT` with a detail on
//! `setup_id` and spends nothing, and an older client's confirm with no id works as before. Built
//! only with `--features postgres-tests`.
//!
//! The codes are computed with the tests' own TOTP (`common/totp.rs`); the app reads the time from
//! a clock that stands still, so a code stays the same through a test.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/totp.rs"]
mod totp;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use erpcraft_auth::clock::{Clock, SystemClock, Timestamp};
use erpcraft_server::{Config, SignInConfig};
use serde_json::{Value, json};
use tempfile::TempDir;

use common::{Fixture, PASSWORD, Reply, User, request};
use totp::{base32_decode, totp};

const SIGN_IN: &str = "/api/v1/auth/sign-in";
const STATUS: &str = "/api/v1/two-factor";
const SETUP: &str = "/api/v1/two-factor/setup";
const CONFIRM: &str = "/api/v1/two-factor/confirm";

/// The key's file in the folder of secrets, and the key.
const KEY_FILE: &str = "two-factor-key";
const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// A TOTP step, in microseconds, and how far into one the clock stands.
const STEP_MICROS: i64 = 30_000_000;
const INTO_STEP_MICROS: i64 = 10_000_000;

/// The length of a UUID as Postgres writes it.
const UUID_LENGTH: usize = 36;

/// The app's clock: 10 seconds into the step it was made in, standing still.
struct StillClock(i64);

impl StillClock {
    fn new() -> Arc<Self> {
        let now = SystemClock.now().unix_micros();
        let step_start = now.checked_div(STEP_MICROS).unwrap().checked_mul(STEP_MICROS).unwrap();
        Arc::new(Self(step_start.checked_add(INTO_STEP_MICROS).unwrap()))
    }

    /// The TOTP step it is.
    fn step(&self) -> u64 {
        let micros = u64::try_from(self.0).unwrap();
        micros.checked_div(u64::try_from(STEP_MICROS).unwrap()).unwrap()
    }
}

impl Clock for StillClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_micros(self.0)
    }
}

/// The app with the key in its folder of secrets and a clock that stands still.
struct Stage {
    fixture: Fixture,
    clock: Arc<StillClock>,
    _secrets: TempDir,
}

/// A set-up begun: its secret and the whole answer.
struct Begun {
    secret: Vec<u8>,
    answer: Value,
}

impl Begun {
    /// The set-up's id, as the answer carries it.
    fn setup_id(&self) -> &str {
        self.answer["setup_id"].as_str().expect("the set-up's id")
    }
}

impl Stage {
    async fn new() -> Self {
        let secrets = tempfile::tempdir().expect("a folder for the secrets");
        std::fs::write(secrets.path().join(KEY_FILE), format!("{KEY}\n")).expect("write the key");
        let clock = StillClock::new();
        let sign_in = SignInConfig { public_url: None, secrets_dir: Some(secrets.path().into()) };
        let config = Config { sign_in, ..Config::default() };
        let fixture = Fixture::with_clock(config, Arc::clone(&clock) as Arc<dyn Clock>).await;
        Self { fixture, clock, _secrets: secrets }
    }

    async fn finish(self) {
        self.fixture.finish().await;
    }

    /// `user` speaking with a session of their own, from a password sign-in.
    async fn session(&self, user: &User) -> User {
        let body = json!({ "tenant": user.tenant_name, "email": user.email, "password": PASSWORD });
        let reply =
            self.fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        let access = reply.body["data"]["access_token"].as_str().unwrap();
        User { api_key: access.to_owned(), ..user.clone() }
    }

    async fn post(&self, session: &User, path: &str, body: &Value) -> Reply {
        self.fixture.call(session, (Method::POST, path), Some(body)).await
    }

    /// Begins a set-up as `session`.
    async fn begin(&self, session: &User) -> Begun {
        let reply = self.post(session, SETUP, &json!({ "current_password": PASSWORD })).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        let answer = reply.body["data"].clone();
        let secret = base32_decode(answer["secret"].as_str().unwrap());
        Begun { secret, answer }
    }

    /// The code `begun`'s secret gives now.
    fn code(&self, begun: &Begun) -> String {
        totp(&begun.secret, self.clock.step(), 6)
    }

    async fn is_on(&self, session: &User) -> Value {
        let reply = self.fixture.call(session, (Method::GET, STATUS), None).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        reply.body["data"]["is_on"].clone()
    }
}

#[tokio::test]
async fn a_set_up_carries_its_id_and_a_confirm_that_names_it_turns_the_factor_on() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let this = stage.session(&user).await;
    let begun = stage.begin(&this).await;
    let body = json!({ "code": stage.code(&begun), "setup_id": begun.setup_id() });
    let confirmed = stage.post(&this, CONFIRM, &body).await;
    let is_on = stage.is_on(&this).await;
    stage.finish().await;

    let answer = begun.answer.as_object().unwrap();
    let mut keys: Vec<&str> = answer.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["otpauth_uri", "secret", "setup_id"], "{:?}", begun.answer);
    assert_eq!(begun.setup_id().len(), UUID_LENGTH, "{}", begun.setup_id());
    assert_eq!(confirmed.status, StatusCode::OK, "{confirmed:?}");
    assert_eq!(is_on, true);
}

#[tokio::test]
async fn a_replaced_set_up_is_refused_as_a_conflict_and_spends_nothing() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let (first_screen, second_screen) = (stage.session(&user).await, stage.session(&user).await);
    let first = stage.begin(&first_screen).await;
    let second = stage.begin(&second_screen).await;
    // A code for the newer secret, typed into the screen that shows the first one.
    let code = stage.code(&second);
    let stale = json!({ "code": code, "setup_id": first.setup_id() });
    let refused = stage.post(&first_screen, CONFIRM, &stale).await;
    let still_off = stage.is_on(&first_screen).await;
    let newer = json!({ "code": code, "setup_id": second.setup_id() });
    let confirmed = stage.post(&second_screen, CONFIRM, &newer).await;
    stage.finish().await;

    assert_ne!(first.setup_id(), second.setup_id());
    assert_eq!(refused.status, StatusCode::CONFLICT, "{refused:?}");
    let error = &refused.body["error"];
    assert_eq!(error["code"], "CONFLICT");
    assert!(error["message"].as_str().unwrap().contains("replaced"), "{error}");
    assert_eq!(
        error["details"],
        json!([{
            "field": "setup_id", "issue": "is not the set-up waiting to be confirmed"
        }])
    );
    // Nothing of the code or the secret comes back.
    assert!(!refused.body.to_string().contains(&code), "{refused:?}");
    assert_eq!(still_off, false);
    assert_eq!(confirmed.status, StatusCode::OK, "the same code still works: {confirmed:?}");
}

#[tokio::test]
async fn an_older_clients_confirm_without_an_id_works_as_before() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let this = stage.session(&user).await;
    let begun = stage.begin(&this).await;
    let confirmed = stage.post(&this, CONFIRM, &json!({ "code": stage.code(&begun) })).await;
    let is_on = stage.is_on(&this).await;
    stage.finish().await;

    assert_eq!(confirmed.status, StatusCode::OK, "{confirmed:?}");
    assert_eq!(is_on, true);
}
