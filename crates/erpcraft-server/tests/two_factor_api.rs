// SPDX-License-Identifier: AGPL-3.0-only
//! Two-factor sign-in against a real Postgres: setting up and confirming (which ends the other
//! sessions and keeps this one), signing in without a code, with a right, a wrong, a reused and a
//! recovery code, new recovery codes, turning it off, an API key refused, no key configured, a
//! changed key, two tenants, and the directory sign-in. Built only with
//! `--features postgres-tests`.
//!
//! The codes are computed here from the base32 secret the setup route returns, with the tests' own
//! SHA-1, HMAC and TOTP (`common/totp.rs`), checked against RFC 6238's vectors, so the
//! server is checked against the standard and not against its own code. The app reads the time
//! from a clock the test moves a 30-second step at a time, so a code is never reused by accident.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/directory_setup.rs"]
mod directory_setup;
#[path = "common/totp.rs"]
mod totp;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axum::http::{Method, StatusCode};
use erpcraft_api::DIRECTORY_SIGN_IN_PATH;
use erpcraft_auth::clock::{Clock, SystemClock, Timestamp};
use erpcraft_server::{Config, SignInConfig};
use serde_json::{Value, json};
use tempfile::TempDir;

use common::db::{OTHER_TENANT, add_other_tenant};
use common::{Fixture, PASSWORD, Reply, TENANT_NAME, User, request};
use directory_setup::{ANA, ANA_PASSWORD, DirectoryStage};
use totp::{base32_decode, totp};

const SIGN_IN: &str = "/api/v1/auth/sign-in";
const STATUS: &str = "/api/v1/two-factor";
const SETUP: &str = "/api/v1/two-factor/setup";
const CONFIRM: &str = "/api/v1/two-factor/confirm";
const RECOVERY_CODES: &str = "/api/v1/two-factor/recovery-codes";
const DISABLE: &str = "/api/v1/two-factor/disable";
const USD: &str = "/api/v1/currencies/USD";

/// The key's file in the folder of secrets.
const KEY_FILE: &str = "two-factor-key";
/// The server's two-factor key, 32 bytes as `openssl rand -hex 32` writes them.
const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
/// Another key, as an administrator who replaced the file would have.
const OTHER_KEY: &str = "f0e1d2c3b4a5968778695a4b3c2d1e0ff0e1d2c3b4a5968778695a4b3c2d1e0f";

/// The other tenant's name (erpcraft-db's `add_other_tenant`).
const OTHER_TENANT_NAME: &str = "Other";

/// A TOTP step, in microseconds: 30 seconds.
const STEP_MICROS: i64 = 30_000_000;
/// How far into a step the clock starts: well away from either edge.
const INTO_STEP_MICROS: i64 = 10_000_000;

#[test]
fn the_tests_own_totp_gives_rfc_6238s_sha1_codes() {
    // RFC 6238, appendix B, SHA-1, with its 20-byte secret; the six-digit codes are the last six
    // digits of its eight-digit ones, as RFC 4226's truncation takes the value modulo 10^digits.
    let secret = base32_decode("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    assert_eq!(secret, b"12345678901234567890");
    for (time, eight) in [
        (59_u64, "94287082"),
        (1_111_111_109, "07081804"),
        (1_111_111_111, "14050471"),
        (1_234_567_890, "89005924"),
        (2_000_000_000, "69279037"),
        (20_000_000_000, "65353130"),
    ] {
        let step = time.checked_div(30).unwrap();
        assert_eq!(totp(&secret, step, 8), eight, "{time}");
        assert_eq!(totp(&secret, step, 6), eight[2..], "{time}");
    }
}

// ---- The stage ----

/// The app's clock: a time the test moves, a step at a time.
struct StepClock(AtomicI64);

impl StepClock {
    /// Now, moved to 10 seconds into the current step.
    fn new() -> Arc<Self> {
        let now = SystemClock.now().unix_micros();
        let step_start = now.checked_div(STEP_MICROS).unwrap().checked_mul(STEP_MICROS).unwrap();
        Arc::new(Self(AtomicI64::new(step_start.checked_add(INTO_STEP_MICROS).unwrap())))
    }

    /// The TOTP step it is now.
    fn step(&self) -> u64 {
        let micros = u64::try_from(self.0.load(Ordering::SeqCst)).unwrap();
        micros.checked_div(u64::try_from(STEP_MICROS).unwrap()).unwrap()
    }

    /// Moves to the next step.
    fn next_step(&self) {
        self.0.fetch_add(STEP_MICROS, Ordering::SeqCst);
    }
}

impl Clock for StepClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_micros(self.0.load(Ordering::SeqCst))
    }
}

/// The app with the key in its folder of secrets, reading the time from a step clock.
struct Stage {
    fixture: Fixture,
    clock: Arc<StepClock>,
    secrets: TempDir,
}

/// A person's factor, as they wrote it down: the secret and the recovery codes.
struct Factor {
    secret: Vec<u8>,
    recovery_codes: Vec<String>,
}

fn write_key(folder: &Path, key: &str) {
    std::fs::write(folder.join(KEY_FILE), format!("{key}\n")).expect("write the key");
}

impl Stage {
    async fn new() -> Self {
        let secrets = tempfile::tempdir().expect("a folder for the secrets");
        write_key(secrets.path(), KEY);
        let clock = StepClock::new();
        let sign_in = SignInConfig { public_url: None, secrets_dir: Some(secrets.path().into()) };
        let config = Config { sign_in, ..Config::default() };
        let fixture = Fixture::with_clock(config, Arc::clone(&clock) as Arc<dyn Clock>).await;
        Self { fixture, clock, secrets }
    }

    async fn finish(self) {
        self.fixture.finish().await;
    }

    /// Signs `user` in at their tenant with `password`, and `code` if given.
    async fn sign_in(&self, user: &User, password: &str, code: Option<&str>) -> Reply {
        sign_in(&self.fixture, user, (password, code)).await
    }

    /// `user` speaking with a session of their own.
    async fn session(&self, user: &User) -> User {
        session(&self.fixture, user).await
    }

    async fn turn_on(&self, session: &User) -> Factor {
        turn_on(&self.fixture, &self.clock, session).await
    }

    /// The code of `factor` now.
    fn code(&self, factor: &Factor) -> String {
        totp(&factor.secret, self.clock.step(), 6)
    }

    /// A code `factor` gives at none of the three steps the server takes now.
    fn wrong_code(&self, factor: &Factor) -> String {
        wrong_code(&factor.secret, self.clock.step())
    }

    async fn post(&self, session: &User, path: &str, body: &Value) -> Reply {
        self.fixture.call(session, (Method::POST, path), Some(body)).await
    }

    async fn status(&self, session: &User) -> Value {
        let reply = self.fixture.call(session, (Method::GET, STATUS), None).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        reply.body["data"].clone()
    }
}

/// Signs `user` in at their tenant with `password`, and `code` if given.
async fn sign_in(fixture: &Fixture, user: &User, (password, code): (&str, Option<&str>)) -> Reply {
    let mut body = json!({ "tenant": user.tenant_name, "email": user.email, "password": password });
    if let Some(code) = code {
        body["code"] = json!(code);
    }
    fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await
}

/// `user` speaking with `token` instead of their API key.
fn with_token(user: &User, token: &str) -> User {
    User { api_key: token.to_owned(), ..user.clone() }
}

/// `user` speaking with a session of their own, from a password sign-in without a code.
async fn session(fixture: &Fixture, user: &User) -> User {
    let reply = sign_in(fixture, user, (PASSWORD, None)).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    with_token(user, reply.body["data"]["access_token"].as_str().unwrap())
}

/// Sets the factor up and confirms it as `session`, then moves the clock on a step, so the next
/// code is a new one.
async fn turn_on(fixture: &Fixture, clock: &StepClock, session: &User) -> Factor {
    let body = json!({ "current_password": PASSWORD });
    let setup = fixture.call(session, (Method::POST, SETUP), Some(&body)).await;
    assert_eq!(setup.status, StatusCode::OK, "{setup:?}");
    let secret = base32_decode(setup.body["data"]["secret"].as_str().unwrap());
    assert_eq!(secret.len(), 20, "a TOTP secret of 160 bits");
    let uri = setup.body["data"]["otpauth_uri"].as_str().unwrap();
    assert!(uri.starts_with("otpauth://totp/ERPCraft"), "{uri}");
    let code = json!({ "code": totp(&secret, clock.step(), 6) });
    let confirmed = fixture.call(session, (Method::POST, CONFIRM), Some(&code)).await;
    assert_eq!(confirmed.status, StatusCode::OK, "{confirmed:?}");
    clock.next_step();
    Factor { secret, recovery_codes: recovery_codes(&confirmed) }
}

/// The recovery codes of an answer, each checked to be `XXXX-XXXX-XXXX-XXXX` in base32.
fn recovery_codes(reply: &Reply) -> Vec<String> {
    let codes: Vec<String> = reply.body["data"]["recovery_codes"]
        .as_array()
        .expect("the recovery codes")
        .iter()
        .map(|code| code.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(codes.len(), 10);
    for code in &codes {
        let groups: Vec<&str> = code.split('-').collect();
        assert_eq!(groups.len(), 4, "{code}");
        let is_base32 = |group: &&str| {
            group.len() == 4
                && group.bytes().all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b))
        };
        assert!(groups.iter().all(is_base32), "{code}");
    }
    let mut distinct = codes.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), codes.len());
    codes
}

/// A six-digit code `secret` gives at none of `step - 1`, `step` and `step + 1`.
fn wrong_code(secret: &[u8], step: u64) -> String {
    let taken: Vec<String> = [step.wrapping_sub(1), step, step.wrapping_add(1)]
        .into_iter()
        .map(|at| totp(secret, at, 6))
        .collect();
    ["123456", "654321", "000000", "999999"]
        .into_iter()
        .find(|code| !taken.iter().any(|taken| taken.as_str() == *code))
        .unwrap()
        .to_owned()
}

/// A recovery code as people may type it: lower case, without hyphens.
fn typed_loosely(code: &str) -> String {
    code.replace('-', "").to_lowercase()
}

fn status_and_code(reply: &Reply) -> (StatusCode, Option<&str>) {
    (reply.status, reply.code())
}

const REQUIRED: (StatusCode, Option<&str>) =
    (StatusCode::UNAUTHORIZED, Some("SECOND_FACTOR_REQUIRED"));
const INVALID: (StatusCode, Option<&str>) =
    (StatusCode::UNAUTHORIZED, Some("SECOND_FACTOR_INVALID"));
const UNAUTHENTICATED: (StatusCode, Option<&str>) =
    (StatusCode::UNAUTHORIZED, Some("UNAUTHENTICATED"));
const UNAVAILABLE: (StatusCode, Option<&str>) =
    (StatusCode::SERVICE_UNAVAILABLE, Some("UNAVAILABLE"));

// ---- The tests ----

#[tokio::test]
async fn confirming_turns_it_on_ends_the_other_sessions_and_keeps_this_one() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let (this, other) = (stage.session(&user).await, stage.session(&user).await);
    let status = stage.status(&this).await;
    let off = json!({
        "is_on": false, "recovery_codes_left": 0, "is_available": true, "is_required": false,
        "setup_proof": "password"
    });
    assert_eq!(status, off);

    let factor = stage.turn_on(&this).await;
    assert_eq!(factor.recovery_codes.len(), 10);
    let status = stage.status(&this).await;
    let on = json!({
        "is_on": true, "recovery_codes_left": 10, "is_available": true, "is_required": false,
        "setup_proof": "password"
    });
    assert_eq!(status, on);
    let kept = stage.fixture.call(&this, (Method::GET, USD), None).await;
    assert_eq!(kept.status, StatusCode::OK, "{kept:?}");
    let ended = stage.fixture.call(&other, (Method::GET, USD), None).await;
    assert_eq!(status_and_code(&ended), UNAUTHENTICATED, "{ended:?}");
    stage.finish().await;
}

#[tokio::test]
async fn setting_up_checks_the_current_password_and_confirming_needs_the_right_code() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let this = stage.session(&user).await;
    let missing = stage.post(&this, SETUP, &json!({})).await;
    assert_eq!(
        status_and_code(&missing),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("VALIDATION_FAILED"))
    );
    assert_eq!(missing.body["error"]["details"][0]["field"], "current_password");
    let wrong = stage.post(&this, SETUP, &json!({ "current_password": "not the password" })).await;
    assert_eq!(status_and_code(&wrong), UNAUTHENTICATED, "{wrong:?}");
    let early = stage.post(&this, CONFIRM, &json!({ "code": "123456" })).await;
    assert_eq!(status_and_code(&early), (StatusCode::CONFLICT, Some("CONFLICT")), "{early:?}");

    let body = json!({ "current_password": PASSWORD });
    let setup = stage.post(&this, SETUP, &body).await;
    let secret = base32_decode(setup.body["data"]["secret"].as_str().unwrap());
    let refused = stage
        .post(&this, CONFIRM, &json!({ "code": wrong_code(&secret, stage.clock.step()) }))
        .await;
    assert_eq!(status_and_code(&refused), INVALID, "{refused:?}");
    assert_eq!(stage.status(&this).await["is_on"], false);
    // Nothing secret comes back in a refusal.
    let text = refused.body.to_string();
    assert!(!text.contains(setup.body["data"]["secret"].as_str().unwrap()), "{text}");
    stage.finish().await;
}

#[tokio::test]
async fn a_password_alone_is_refused_and_a_wrong_one_reads_as_before() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let plain = stage.fixture.user("bea@example.com", &[]).await;
    let factor = stage.turn_on(&stage.session(&user).await).await;

    let alone = stage.sign_in(&user, PASSWORD, None).await;
    assert_eq!(status_and_code(&alone), REQUIRED, "{alone:?}");
    // A wrong password reads exactly as for someone without a factor, with a code or without.
    let without = stage.sign_in(&plain, "not the password", None).await;
    let code = stage.code(&factor);
    for reply in [
        stage.sign_in(&user, "not the password", None).await,
        stage.sign_in(&user, "not the password", Some(&code)).await,
    ] {
        assert_eq!(status_and_code(&reply), UNAUTHENTICATED, "{reply:?}");
        assert_eq!(reply.body["error"], without.body["error"]);
    }
    // The code was not spent by a refused password.
    let signed_in = stage.sign_in(&user, PASSWORD, Some(&code)).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{signed_in:?}");
    stage.finish().await;
}

#[tokio::test]
async fn a_code_works_once_a_wrong_one_never_and_a_recovery_code_once() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let factor = stage.turn_on(&stage.session(&user).await).await;

    let code = stage.code(&factor);
    let right = stage.sign_in(&user, PASSWORD, Some(&code)).await;
    assert_eq!(right.status, StatusCode::OK, "{right:?}");
    let reused = stage.sign_in(&user, PASSWORD, Some(&code)).await;
    assert_eq!(status_and_code(&reused), INVALID, "{reused:?}");
    let wrong = stage.sign_in(&user, PASSWORD, Some(&stage.wrong_code(&factor))).await;
    assert_eq!(status_and_code(&wrong), INVALID, "{wrong:?}");
    assert_eq!(wrong.body["error"], reused.body["error"]);

    let recovery = typed_loosely(&factor.recovery_codes[0]);
    let recovered = stage.sign_in(&user, PASSWORD, Some(&recovery)).await;
    assert_eq!(recovered.status, StatusCode::OK, "{recovered:?}");
    let again = stage.sign_in(&user, PASSWORD, Some(&factor.recovery_codes[0])).await;
    assert_eq!(status_and_code(&again), INVALID, "{again:?}");
    let session = with_token(&user, recovered.body["data"]["access_token"].as_str().unwrap());
    assert_eq!(stage.status(&session).await["recovery_codes_left"], 9);

    stage.clock.next_step();
    let next = stage.sign_in(&user, PASSWORD, Some(&stage.code(&factor))).await;
    assert_eq!(next.status, StatusCode::OK, "{next:?}");
    stage.finish().await;
}

#[tokio::test]
async fn new_recovery_codes_replace_the_old_and_turning_it_off_lets_the_password_in() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let this = stage.session(&user).await;
    let factor = stage.turn_on(&this).await;

    let wrong =
        stage.post(&this, RECOVERY_CODES, &json!({ "code": stage.wrong_code(&factor) })).await;
    assert_eq!(status_and_code(&wrong), INVALID, "{wrong:?}");
    let replaced = stage.post(&this, RECOVERY_CODES, &json!({ "code": stage.code(&factor) })).await;
    assert_eq!(replaced.status, StatusCode::OK, "{replaced:?}");
    let new_codes = recovery_codes(&replaced);
    assert!(new_codes.iter().all(|code| !factor.recovery_codes.contains(code)));
    let old = stage.sign_in(&user, PASSWORD, Some(&factor.recovery_codes[0])).await;
    assert_eq!(status_and_code(&old), INVALID, "{old:?}");

    // Turned off with a recovery code, which needs no app.
    let off = stage.post(&this, DISABLE, &json!({ "code": new_codes[0] })).await;
    assert_eq!(off.status, StatusCode::NO_CONTENT, "{off:?}");
    assert_eq!(
        stage.status(&this).await,
        json!({
            "is_on": false, "recovery_codes_left": 0, "is_available": true, "is_required": false,
            "setup_proof": "password"
        })
    );
    let alone = stage.sign_in(&user, PASSWORD, None).await;
    assert_eq!(alone.status, StatusCode::OK, "{alone:?}");
    let again = stage.post(&this, DISABLE, &json!({ "code": new_codes[1] })).await;
    assert_eq!(status_and_code(&again), (StatusCode::CONFLICT, Some("CONFLICT")), "{again:?}");
    stage.finish().await;
}

#[tokio::test]
async fn an_api_key_can_neither_read_nor_change_the_factor() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let forbidden = (StatusCode::FORBIDDEN, Some("FORBIDDEN"));
    let read = stage.fixture.call(&user, (Method::GET, STATUS), None).await;
    assert_eq!(status_and_code(&read), forbidden, "{read:?}");
    let body = json!({ "current_password": PASSWORD });
    let setup = stage.post(&user, SETUP, &body).await;
    assert_eq!(status_and_code(&setup), forbidden, "{setup:?}");
    let off = stage.post(&user, DISABLE, &json!({ "code": "123456" })).await;
    assert_eq!(status_and_code(&off), forbidden, "{off:?}");
    let session = stage.session(&user).await;
    assert_eq!(stage.status(&session).await["is_on"], false);
    stage.finish().await;
}

#[tokio::test]
async fn without_a_key_codes_from_the_app_are_refused_and_recovery_codes_still_work() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let other = stage.fixture.user("bea@example.com", &[]).await;
    let factor = stage.turn_on(&stage.session(&user).await).await;
    std::fs::remove_file(stage.secrets.path().join(KEY_FILE)).expect("remove the key");

    let code = stage.code(&factor);
    let unchecked = stage.sign_in(&user, PASSWORD, Some(&code)).await;
    assert_eq!(status_and_code(&unchecked), UNAVAILABLE, "{unchecked:?}");
    let alone = stage.sign_in(&user, PASSWORD, None).await;
    assert_eq!(status_and_code(&alone), REQUIRED, "{alone:?}");
    let recovered = stage.sign_in(&user, PASSWORD, Some(&factor.recovery_codes[0])).await;
    assert_eq!(recovered.status, StatusCode::OK, "{recovered:?}");

    // Nobody can set a factor up, and a person without one signs in as before.
    let session = stage.session(&other).await;
    assert_eq!(stage.status(&session).await["is_available"], false);
    let setup = stage.post(&session, SETUP, &json!({ "current_password": PASSWORD })).await;
    assert_eq!(status_and_code(&setup), UNAVAILABLE, "{setup:?}");
    stage.finish().await;
}

#[tokio::test]
async fn a_server_with_no_folder_of_secrets_runs_as_before() {
    let fixture = Fixture::new().await;
    let user = fixture.user("ana@example.com", &[]).await;
    let this = session(&fixture, &user).await;
    let status = fixture.call(&this, (Method::GET, STATUS), None).await;
    assert_eq!(
        status.body["data"],
        json!({
            "is_on": false, "recovery_codes_left": 0, "is_available": false, "is_required": false,
            "setup_proof": "password"
        })
    );
    let setup = fixture
        .call(&this, (Method::POST, SETUP), Some(&json!({ "current_password": PASSWORD })))
        .await;
    assert_eq!(status_and_code(&setup), UNAVAILABLE, "{setup:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_changed_key_refuses_codes_from_the_app_until_it_is_put_back() {
    let stage = Stage::new().await;
    let user = stage.fixture.user("ana@example.com", &[]).await;
    let this = stage.session(&user).await;
    let factor = stage.turn_on(&this).await;
    write_key(stage.secrets.path(), OTHER_KEY);
    // Its codes can't be checked here, so the client is told to ask for a recovery code.
    assert_eq!(stage.status(&this).await["is_available"], false);

    let changed = stage.sign_in(&user, PASSWORD, Some(&stage.code(&factor))).await;
    assert_eq!(status_and_code(&changed), UNAVAILABLE, "{changed:?}");
    let recovered = stage.sign_in(&user, PASSWORD, Some(&factor.recovery_codes[0])).await;
    assert_eq!(recovered.status, StatusCode::OK, "{recovered:?}");

    write_key(stage.secrets.path(), KEY);
    stage.clock.next_step();
    let back = stage.sign_in(&user, PASSWORD, Some(&stage.code(&factor))).await;
    assert_eq!(back.status, StatusCode::OK, "{back:?}");
    stage.finish().await;
}

#[tokio::test]
async fn each_tenant_has_its_own_factor_for_the_same_email() {
    let stage = Stage::new().await;
    add_other_tenant(&stage.fixture.db).await;
    let ours = stage.fixture.user("ana@example.com", &[]).await;
    let other = (OTHER_TENANT, OTHER_TENANT_NAME);
    let theirs = stage.fixture.user_in(other, ("ana@example.com", &[])).await;
    let factor = stage.turn_on(&stage.session(&ours).await).await;

    let alone = stage.sign_in(&theirs, PASSWORD, None).await;
    assert_eq!(alone.status, StatusCode::OK, "the other tenant's user has no factor: {alone:?}");
    let other_factor = stage.turn_on(&stage.session(&theirs).await).await;
    assert_ne!(factor.secret, other_factor.secret);
    // Our code is not theirs: refused at the other tenant, unless it happens to be theirs too.
    let code = stage.code(&factor);
    let taken = [
        stage.clock.step().wrapping_sub(1),
        stage.clock.step(),
        stage.clock.step().wrapping_add(1),
    ];
    if taken.iter().all(|step| totp(&other_factor.secret, *step, 6) != code) {
        let refused = stage.sign_in(&theirs, PASSWORD, Some(&code)).await;
        assert_eq!(status_and_code(&refused), INVALID, "{refused:?}");
    }
    let recovered = stage.sign_in(&theirs, PASSWORD, Some(&factor.recovery_codes[0])).await;
    assert_eq!(status_and_code(&recovered), INVALID, "{recovered:?}");
    let ours_in = stage.sign_in(&ours, PASSWORD, Some(&code)).await;
    assert_eq!(ours_in.status, StatusCode::OK, "{ours_in:?}");
    stage.finish().await;
}

#[tokio::test]
async fn a_directory_sign_in_needs_the_code_too() {
    let clock = StepClock::new();
    let stage = DirectoryStage::with_clock(Arc::clone(&clock) as Arc<dyn Clock>).await;
    write_key(stage.secrets.path(), KEY);
    let (ana, session) = stage.ana_signed_in().await;
    let directory_session = with_token(&ana, session["access_token"].as_str().unwrap());
    let factor = turn_on(&stage.fixture, &clock, &directory_session).await;
    let code = totp(&factor.secret, clock.step(), 6);

    let alone = directory_sign_in(&stage, ANA_PASSWORD, None).await;
    assert_eq!(status_and_code(&alone), REQUIRED, "{alone:?}");
    let wrong_password = directory_sign_in(&stage, "not the password", Some(&code)).await;
    assert_eq!(status_and_code(&wrong_password), UNAUTHENTICATED, "{wrong_password:?}");
    let wrong = wrong_code(&factor.secret, clock.step());
    let refused = directory_sign_in(&stage, ANA_PASSWORD, Some(&wrong)).await;
    assert_eq!(status_and_code(&refused), INVALID, "{refused:?}");
    let right = directory_sign_in(&stage, ANA_PASSWORD, Some(&code)).await;
    assert_eq!(right.status, StatusCode::OK, "{right:?}");
    let reused = directory_sign_in(&stage, ANA_PASSWORD, Some(&code)).await;
    assert_eq!(status_and_code(&reused), INVALID, "{reused:?}");
    let recovered = directory_sign_in(&stage, ANA_PASSWORD, Some(&factor.recovery_codes[0])).await;
    assert_eq!(recovered.status, StatusCode::OK, "{recovered:?}");
    stage.finish().await;
}

/// Signs Ana in through the directory with `password`, and `code` if given.
async fn directory_sign_in(stage: &DirectoryStage, password: &str, code: Option<&str>) -> Reply {
    let mut body = json!({ "tenant": TENANT_NAME, "user_name": ANA, "password": password });
    if let Some(code) = code {
        body["code"] = json!(code);
    }
    stage.post(DIRECTORY_SIGN_IN_PATH, &body).await
}
