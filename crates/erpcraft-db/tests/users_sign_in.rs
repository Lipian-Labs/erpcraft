// SPDX-License-Identifier: AGPL-3.0-only
//! erpcraft-auth's sign-in service against the migrated database (#60): every refusal the issue
//! names (wrong password, disabled user, expired and revoked tokens, another tenant's token,
//! a reused refresh token, a locked account, an address over its limit, a revoked API key, wrong
//! current passwords recorded as failures, a proof of the current password outlived by a
//! reset), and
//! the guarantees around them, among them the re-check a sign-in makes after argon2 (a session
//! starts only while the hash verified is still stored and the user still enabled). Built only
//! with `--features postgres-tests`.
//!
//! The service runs as the application role, through a pool whose connections `SET ROLE
//! erpcraft_app`, so these tests also prove the migration grants it enough. Time comes from a
//! fake clock the tests move; nothing sleeps.
//!
//! The tests live here, not in erpcraft-auth, because they need this crate's migrated test
//! databases (`common`), which can't be shared across crates without moving them.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use erpcraft_auth::clock::{Clock, Timestamp};
use erpcraft_auth::limits::{ACCOUNT_FAILURE_WINDOW, ACCOUNT_MAX_FAILURES, ADDRESS_MAX_FAILURES};
use erpcraft_auth::password::Password;
use erpcraft_auth::token::{ACCESS_TOKEN_LIFETIME, REFRESH_TOKEN_LIFETIME};
use erpcraft_auth::user::{NewUser, PreparedPassword, UserType};
use erpcraft_auth::{
    ApiKeyId, AuthError, AuthService, CredentialRefusal, CurrentPassword, Principal, SessionTokens,
    SignIn, TenantId, TokenRefusal, UserId,
};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Executor};

use common::{APP_ROLE, INSUFFICIENT_PRIVILEGE, SYNC_IDS, TENANT, TestDb, sqlstate};

/// 2026-12-10T00:00:00Z, where every test's clock starts.
const START: i64 = 1_796_860_800_000_000;
const SEEDED_TENANT: TenantId = TenantId(TENANT);
/// A second tenant, made by the tests that need one.
const OTHER_TENANT: TenantId = TenantId(2);
const EMAIL: &str = "ana@example.com";
const PASSWORD: &str = "correct horse battery staple";
const WRONG_PASSWORD: &str = "correct horse battery stapler";
const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
const OTHER_ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
const ONE_MICROSECOND: Duration = Duration::from_micros(1);

/// A clock the test moves by hand.
struct FakeClock(AtomicI64);

impl FakeClock {
    fn advance(&self, by: Duration) {
        self.0.fetch_add(i64::try_from(by.as_micros()).unwrap(), Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_micros(self.0.load(Ordering::SeqCst))
    }
}

/// A migrated database, the service over it as the application role, and its clock.
struct Fixture {
    db: TestDb,
    app_pool: PgPool,
    clock: Arc<FakeClock>,
    auth: AuthService,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::new().await;
        let app_pool = PgPoolOptions::new()
            .max_connections(2)
            .after_connect(|conn, _meta| {
                Box::pin(async move {
                    conn.execute(AssertSqlSafe(format!("SET ROLE {APP_ROLE}"))).await?;
                    Ok(())
                })
            })
            .connect_with(db.admin.clone().database(&db.name))
            .await
            .expect("connect as the application role");
        let clock = Arc::new(FakeClock(AtomicI64::new(START)));
        let auth = AuthService::new(app_pool.clone(), clock.clone()).expect("start the service");
        Self { db, app_pool, clock, auth }
    }

    async fn finish(self) {
        self.app_pool.close().await;
        self.db.drop_db().await;
    }

    /// Creates a user `email` of `tenant` with password `PASSWORD`.
    async fn add_user(&self, tenant: TenantId, email: &str) -> UserId {
        let new_user = NewUser {
            email,
            full_name: "Ana Lopez",
            language: Some("en-US"),
            time_zone: Some("America/Chicago"),
            user_type: UserType::Staff,
        };
        let user = self.auth.create_user(tenant, &new_user).await.expect("create the user");
        let password = Password::new(PASSWORD.to_owned());
        self.auth.set_password(tenant, user, password).await.expect("set the password");
        user
    }

    async fn sign_in(&self, tenant: TenantId, (email, password): (&str, &str)) -> SignInResult {
        self.sign_in_from(tenant, (email, password), ADDRESS).await
    }

    async fn sign_in_from(
        &self,
        tenant: TenantId,
        (email, password): (&str, &str),
        client_address: IpAddr,
    ) -> SignInResult {
        let password = Password::new(password.to_owned());
        self.auth.sign_in(tenant, SignIn { email, password, client_address }).await
    }

    /// Creates `OTHER_TENANT`.
    async fn add_other_tenant(&self) {
        sqlx::raw_sql(AssertSqlSafe(format!(
            "INSERT INTO tenants (id, name) OVERRIDING SYSTEM VALUE VALUES ({}, 'Other'); \
             {SYNC_IDS}",
            OTHER_TENANT.0
        )))
        .execute(&self.db.pool)
        .await
        .expect("create the other tenant");
    }
}

type SignInResult = Result<SessionTokens, AuthError>;

/// The refusal inside a token error, or a failure naming what came instead.
fn token_refusal<T: std::fmt::Debug>(result: Result<T, AuthError>) -> TokenRefusal {
    match result {
        Err(AuthError::TokenRefused(refusal)) => refusal,
        other => panic!("expected a refused token, got {other:?}"),
    }
}

/// The refusal inside a credentials error, or a failure naming what came instead.
/// Also checks the text a client would see, which must be the same for every refusal.
fn credential_refusal(result: SignInResult) -> CredentialRefusal {
    match result {
        Err(AuthError::InvalidCredentials(refusal)) => {
            let shown = AuthError::InvalidCredentials(refusal).to_string();
            assert_eq!(shown, "invalid credentials");
            refusal
        }
        other => panic!("expected invalid credentials, got {other:?}"),
    }
}

#[tokio::test]
async fn signing_in_gives_tokens_that_authenticate() {
    let f = Fixture::new().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, ("  Ana@Example.COM ", PASSWORD)).await.unwrap();
    assert_eq!(tokens.user_id, user);
    let now = f.clock.now();
    assert_eq!(Some(tokens.access_expires_at), now.checked_add(ACCESS_TOKEN_LIFETIME));
    assert_eq!(Some(tokens.refresh_expires_at), now.checked_add(REFRESH_TOKEN_LIFETIME));
    let principal = f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await;
    assert_eq!(principal.unwrap(), Principal { tenant_id: SEEDED_TENANT, user_id: user });
    f.finish().await;
}

#[tokio::test]
async fn only_the_hash_of_a_token_is_stored() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    let matching: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM access_tokens WHERE token_hash = sha256(convert_to($1, 'UTF8'))",
    )
    .bind(tokens.access_token.expose())
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    assert_eq!(matching, 1);
    f.finish().await;
}

#[tokio::test]
async fn a_wrong_password_is_refused() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let refused = f.sign_in(SEEDED_TENANT, (EMAIL, WRONG_PASSWORD)).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::WrongPassword);
    f.finish().await;
}

#[tokio::test]
async fn an_unknown_email_is_refused_like_a_wrong_password() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let refused = f.sign_in(SEEDED_TENANT, ("bea@example.com", PASSWORD)).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::UnknownEmail);
    let refused = f.sign_in(SEEDED_TENANT, ("not an email", PASSWORD)).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::UnknownEmail);
    f.finish().await;
}

#[tokio::test]
async fn a_disabled_user_is_refused_like_a_wrong_password() {
    let f = Fixture::new().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    f.auth.disable_user(SEEDED_TENANT, user).await.unwrap();
    let refused = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::UserDisabled);
    f.finish().await;
}

#[tokio::test]
async fn disabling_a_user_revokes_their_sessions_and_stops_their_api_keys() {
    let f = Fixture::new().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    let key = f.auth.create_api_key(SEEDED_TENANT, user, "Brake press 2").await.unwrap();
    f.auth.disable_user(SEEDED_TENANT, user).await.unwrap();
    let access = f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await;
    assert_eq!(token_refusal(access), TokenRefusal::Revoked);
    let refresh = f.auth.refresh(SEEDED_TENANT, tokens.refresh_token.expose()).await;
    assert_eq!(token_refusal(refresh), TokenRefusal::Revoked);
    let api = f.auth.authenticate_api_key(SEEDED_TENANT, key.key.expose()).await;
    assert_eq!(token_refusal(api), TokenRefusal::UserDisabled);
    f.finish().await;
}

#[tokio::test]
async fn an_access_token_is_refused_once_it_expires() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    f.clock.advance(ACCESS_TOKEN_LIFETIME.checked_sub(ONE_MICROSECOND).unwrap());
    assert!(f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await.is_ok());
    f.clock.advance(ONE_MICROSECOND);
    let expired = f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await;
    assert_eq!(token_refusal(expired), TokenRefusal::Expired);
    f.finish().await;
}

#[tokio::test]
async fn a_refresh_token_is_refused_once_it_expires() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    f.clock.advance(REFRESH_TOKEN_LIFETIME);
    let expired = f.auth.refresh(SEEDED_TENANT, tokens.refresh_token.expose()).await;
    assert_eq!(token_refusal(expired), TokenRefusal::Expired);
    f.finish().await;
}

#[tokio::test]
async fn signing_out_revokes_the_session() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    f.auth.sign_out(SEEDED_TENANT, tokens.access_token.expose()).await.unwrap();
    let access = f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await;
    assert_eq!(token_refusal(access), TokenRefusal::Revoked);
    let refresh = f.auth.refresh(SEEDED_TENANT, tokens.refresh_token.expose()).await;
    assert_eq!(token_refusal(refresh), TokenRefusal::Revoked);
    // Signing out again, with the refresh token this time, is harmless.
    f.auth.sign_out(SEEDED_TENANT, tokens.refresh_token.expose()).await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn another_tenants_token_is_refused() {
    let f = Fixture::new().await;
    f.add_other_tenant().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    f.add_user(OTHER_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    let key = f.auth.create_api_key(SEEDED_TENANT, user, "Integration").await.unwrap();
    let access = f.auth.authenticate(OTHER_TENANT, tokens.access_token.expose()).await;
    assert_eq!(token_refusal(access), TokenRefusal::Unknown);
    let refresh = f.auth.refresh(OTHER_TENANT, tokens.refresh_token.expose()).await;
    assert_eq!(token_refusal(refresh), TokenRefusal::Unknown);
    let api = f.auth.authenticate_api_key(OTHER_TENANT, key.key.expose()).await;
    assert_eq!(token_refusal(api), TokenRefusal::Unknown);
    let sign_out = f.auth.sign_out(OTHER_TENANT, tokens.access_token.expose()).await;
    assert_eq!(token_refusal(sign_out), TokenRefusal::Unknown);
    // The other tenant's attempt to sign it out did nothing.
    assert!(f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn a_refresh_token_is_spent_and_reusing_it_revokes_the_session() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let first = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    f.clock.advance(Duration::from_mins(10));
    let second = f.auth.refresh(SEEDED_TENANT, first.refresh_token.expose()).await.unwrap();
    assert!(f.auth.authenticate(SEEDED_TENANT, second.access_token.expose()).await.is_ok());
    let reused = f.auth.refresh(SEEDED_TENANT, first.refresh_token.expose()).await;
    assert_eq!(token_refusal(reused), TokenRefusal::Reused);
    let access = f.auth.authenticate(SEEDED_TENANT, second.access_token.expose()).await;
    assert_eq!(token_refusal(access), TokenRefusal::Revoked);
    let refresh = f.auth.refresh(SEEDED_TENANT, second.refresh_token.expose()).await;
    assert_eq!(token_refusal(refresh), TokenRefusal::Revoked);
    f.finish().await;
}

#[tokio::test]
async fn repeated_failures_lock_the_account_for_the_window() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    for _ in 0..ACCOUNT_MAX_FAILURES {
        let refused = f.sign_in(SEEDED_TENANT, (EMAIL, WRONG_PASSWORD)).await;
        assert_eq!(credential_refusal(refused), CredentialRefusal::WrongPassword);
    }
    let retry_at = f.clock.now().checked_add(ACCOUNT_FAILURE_WINDOW).unwrap();
    let locked = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await;
    assert!(matches!(locked, Err(AuthError::AccountLocked { retry_at: at }) if at == retry_at));
    f.clock.advance(ACCOUNT_FAILURE_WINDOW);
    assert!(f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.is_ok());
    f.finish().await;
}

/// A check of `principal`'s current password, typed as `password`, from `ADDRESS`.
fn current(principal: Principal, password: &str) -> CurrentPassword {
    let password = Password::new(password.to_owned());
    CurrentPassword { principal, password, client_address: ADDRESS }
}

#[tokio::test]
async fn wrong_current_passwords_lock_the_account_and_a_password_change_clears_nothing() {
    let f = Fixture::new().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    let ana = Principal { tenant_id: SEEDED_TENANT, user_id: user };
    for _ in 1..ACCOUNT_MAX_FAILURES {
        let wrong = f.auth.check_current_password(current(ana, WRONG_PASSWORD)).await;
        let wrong_password = CredentialRefusal::WrongPassword;
        assert!(matches!(wrong, Err(AuthError::InvalidCredentials(r)) if r == wrong_password));
    }
    // A right one and a password change record nothing, so the failures before them still count.
    let proof = f.auth.check_current_password(current(ana, PASSWORD)).await.unwrap();
    assert_eq!(proof.principal(), ana);
    let new_password = "a much longer and newer passphrase";
    f.auth.set_password(SEEDED_TENANT, user, Password::new(new_password.to_owned())).await.unwrap();
    let stale = f.auth.check_current_password(current(ana, PASSWORD)).await;
    assert!(matches!(stale, Err(AuthError::InvalidCredentials(_))), "{stale:?}");
    let locked = f.sign_in(SEEDED_TENANT, (EMAIL, new_password)).await;
    assert!(matches!(locked, Err(AuthError::AccountLocked { .. })), "{locked:?}");
    // Refused as the sign-in is, though the password given is right.
    let right = f.auth.check_current_password(current(ana, new_password)).await;
    assert!(matches!(right, Err(AuthError::AccountLocked { .. })), "{right:?}");
    let nobody = Principal { tenant_id: SEEDED_TENANT, user_id: UserId(i64::MAX) };
    let missing = f.auth.check_current_password(current(nobody, PASSWORD)).await;
    assert!(matches!(missing, Err(AuthError::NotFound)), "{missing:?}");
    f.finish().await;
}

#[tokio::test]
async fn a_proof_of_the_current_password_no_longer_holds_once_it_was_reset() {
    let f = Fixture::new().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    let ana = Principal { tenant_id: SEEDED_TENANT, user_id: user };
    let proof = f.auth.check_current_password(current(ana, PASSWORD)).await.unwrap();
    let mut tx = f.app_pool.begin().await.unwrap();
    f.auth.ensure_password_unchanged_on(&mut tx, (SEEDED_TENANT, user), &proof).await.unwrap();
    tx.rollback().await.unwrap();
    let reset = Password::new("a reset by an administrator, long".to_owned());
    f.auth.set_password(SEEDED_TENANT, user, reset).await.unwrap();

    let mut tx = f.app_pool.begin().await.unwrap();
    let held = f.auth.ensure_password_unchanged_on(&mut tx, (SEEDED_TENANT, user), &proof).await;
    tx.rollback().await.unwrap();

    let wrong_password = CredentialRefusal::WrongPassword;
    let refused = matches!(held, Err(AuthError::InvalidCredentials(r)) if r == wrong_password);
    assert!(refused, "{held:?}");
    f.finish().await;
}

#[tokio::test]
async fn an_email_nobody_has_locks_too_so_a_lock_reveals_nothing() {
    let f = Fixture::new().await;
    for _ in 0..ACCOUNT_MAX_FAILURES {
        let refused = f.sign_in(SEEDED_TENANT, ("bea@example.com", PASSWORD)).await;
        assert_eq!(credential_refusal(refused), CredentialRefusal::UnknownEmail);
    }
    let locked = f.sign_in(SEEDED_TENANT, ("bea@example.com", PASSWORD)).await;
    assert!(matches!(locked, Err(AuthError::AccountLocked { .. })), "{locked:?}");
    f.finish().await;
}

#[tokio::test]
async fn an_address_over_its_limit_waits_while_others_sign_in() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    // As many failures from ADDRESS as the limit allows, each for a different email so no
    // account locks; recorded directly, since hashing that many passwords would only be slow.
    sqlx::query(
        "INSERT INTO sign_in_attempts (tenant_id, attempted_at, email, client_address, outcome) \
         SELECT $1, 'epoch'::timestamptz + $2::bigint * interval '1 microsecond', \
                format('nobody%s@example.com', n), $3::inet, 'failed' \
           FROM generate_series(1, $4::int) AS n",
    )
    .bind(TENANT)
    .bind(START)
    .bind(ADDRESS.to_string())
    .bind(i64::from(ADDRESS_MAX_FAILURES))
    .execute(&f.db.pool)
    .await
    .unwrap();
    f.clock.advance(Duration::from_mins(1));
    let limited = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await;
    assert!(matches!(limited, Err(AuthError::RateLimited { .. })), "{limited:?}");
    assert!(f.sign_in_from(SEEDED_TENANT, (EMAIL, PASSWORD), OTHER_ADDRESS).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn a_revoked_api_key_is_refused() {
    let f = Fixture::new().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    let key = f.auth.create_api_key(SEEDED_TENANT, user, "Brake press 2").await.unwrap();
    let principal = f.auth.authenticate_api_key(SEEDED_TENANT, key.key.expose()).await;
    assert_eq!(principal.unwrap(), Principal { tenant_id: SEEDED_TENANT, user_id: user });
    f.auth.revoke_api_key(SEEDED_TENANT, key.id).await.unwrap();
    let revoked = f.auth.authenticate_api_key(SEEDED_TENANT, key.key.expose()).await;
    assert_eq!(token_refusal(revoked), TokenRefusal::Revoked);
    let missing = f.auth.revoke_api_key(SEEDED_TENANT, ApiKeyId(i64::MAX)).await;
    assert!(matches!(missing, Err(AuthError::NotFound)), "{missing:?}");
    f.finish().await;
}

#[tokio::test]
async fn an_email_is_unique_per_tenant_but_free_in_another() {
    let f = Fixture::new().await;
    f.add_other_tenant().await;
    let here = f.add_user(SEEDED_TENANT, EMAIL).await;
    let again = NewUser {
        email: "ANA@example.com",
        full_name: "Another Ana",
        language: None,
        time_zone: None,
        user_type: UserType::Portal,
    };
    let taken = f.auth.create_user(SEEDED_TENANT, &again).await;
    assert!(matches!(taken, Err(AuthError::EmailTaken)), "{taken:?}");
    let there = f.add_user(OTHER_TENANT, EMAIL).await;
    let signed_in_here = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    let signed_in_there = f.sign_in(OTHER_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    assert_eq!((signed_in_here.user_id, signed_in_there.user_id), (here, there));
    f.finish().await;
}

#[tokio::test]
async fn setting_a_password_checks_the_policy_and_signs_the_user_out() {
    let f = Fixture::new().await;
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    let tokens = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await.unwrap();
    let weak = f.auth.set_password(SEEDED_TENANT, user, Password::new("short".to_owned())).await;
    assert!(matches!(weak, Err(AuthError::WeakPassword(_))), "{weak:?}");
    let new_password = "a much longer and newer passphrase";
    let changed = Password::new(new_password.to_owned());
    f.auth.set_password(SEEDED_TENANT, user, changed).await.unwrap();
    let access = f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await;
    assert_eq!(token_refusal(access), TokenRefusal::Revoked);
    let old = f.sign_in(SEEDED_TENANT, (EMAIL, PASSWORD)).await;
    assert_eq!(credential_refusal(old), CredentialRefusal::WrongPassword);
    assert!(f.sign_in(SEEDED_TENANT, (EMAIL, new_password)).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn the_application_role_cannot_read_or_write_password_hashes() {
    let f = Fixture::new().await;
    f.add_user(SEEDED_TENANT, EMAIL).await;
    let mut app = f.db.connect_as_app().await;
    let read = sqlx::query("SELECT password_hash FROM user_passwords")
        .fetch_all(&mut app)
        .await
        .expect_err("the application role may not read password hashes");
    assert_eq!(sqlstate(&read).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{read}");
    let written = sqlx::query("UPDATE user_passwords SET password_hash = '$argon2id$forged'")
        .execute(&mut app)
        .await
        .expect_err("the application role may not write password hashes");
    assert_eq!(sqlstate(&written).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{written}");
    // What it may see: when a password was last changed, and the user rows, which hold no hash.
    let changed: i64 = sqlx::query_scalar("SELECT count(changed_at) FROM user_passwords")
        .fetch_one(&mut app)
        .await
        .unwrap();
    assert_eq!(changed, 1);
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
          WHERE table_schema = current_schema() AND table_name = 'user'",
    )
    .fetch_all(&mut app)
    .await
    .unwrap();
    assert!(columns.iter().all(|column| !column.contains("password")), "{columns:?}");
    f.finish().await;
}

/// User `EMAIL`, whose password `PASSWORD` is stored, committed, from the prepared password
/// returned: the hash a sign-in would have verified.
async fn verified_password(f: &Fixture) -> (Principal, PreparedPassword) {
    let user = f.add_user(SEEDED_TENANT, EMAIL).await;
    let prepared = f.auth.prepare_password(Password::new(PASSWORD.to_owned())).await.unwrap();
    let mut tx = f.app_pool.begin().await.unwrap();
    f.auth.set_password_on(&mut tx, (SEEDED_TENANT, user), &prepared).await.unwrap();
    tx.commit().await.unwrap();
    (Principal { tenant_id: SEEDED_TENANT, user_id: user }, prepared)
}

/// Runs the session-start step for `principal` with `verified` in a transaction of its own,
/// committed whatever the answer, as `sign_in` commits a refusal's record.
async fn start_session(
    f: &Fixture,
    (principal, verified): (Principal, &PreparedPassword),
) -> SignInResult {
    let mut tx = f.app_pool.begin().await.unwrap();
    let from = (principal, ADDRESS);
    let started = f.auth.start_session_if_password_unchanged(&mut tx, from, verified).await;
    tx.commit().await.unwrap();
    started
}

/// The sessions `principal` has, revoked or not.
async fn sessions_of(f: &Fixture, principal: Principal) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM user_sessions WHERE tenant_id = $1 AND user_id = $2")
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_one(&f.db.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_session_starts_while_the_hash_verified_is_still_stored() {
    let f = Fixture::new().await;
    let (principal, verified) = verified_password(&f).await;

    let started = start_session(&f, (principal, &verified)).await;

    let tokens = started.unwrap();
    assert_eq!(tokens.user_id, principal.user_id);
    let authenticated = f.auth.authenticate(SEEDED_TENANT, tokens.access_token.expose()).await;
    assert_eq!(authenticated.unwrap(), principal);
    assert_eq!(sessions_of(&f, principal).await, 1);
    f.finish().await;
}

#[tokio::test]
async fn a_hash_replaced_after_it_was_verified_starts_no_session() {
    let f = Fixture::new().await;
    let (principal, verified) = verified_password(&f).await;
    let replacement = Password::new(WRONG_PASSWORD.to_owned());
    f.auth.set_password(SEEDED_TENANT, principal.user_id, replacement).await.unwrap();

    let started = start_session(&f, (principal, &verified)).await;

    assert_eq!(credential_refusal(started), CredentialRefusal::WrongPassword);
    assert_eq!(sessions_of(&f, principal).await, 0);
    f.finish().await;
}

#[tokio::test]
async fn a_user_disabled_after_the_password_was_verified_starts_no_session() {
    let f = Fixture::new().await;
    let (principal, verified) = verified_password(&f).await;
    f.auth.disable_user(SEEDED_TENANT, principal.user_id).await.unwrap();

    let started = start_session(&f, (principal, &verified)).await;

    assert_eq!(credential_refusal(started), CredentialRefusal::UserDisabled);
    assert_eq!(sessions_of(&f, principal).await, 0);
    f.finish().await;
}
