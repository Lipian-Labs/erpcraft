// SPDX-License-Identifier: AGPL-3.0-only
//! erpcraft-auth's check of the current password (users changing their own) against the migrated
//! database: wrong ones recorded as failed sign-ins lock the account (a right one and a password
//! change clearing none, a locked account refused though the password given is right), a wrong
//! one recorded only when the caller says so (a pending refusal dropped or withdrawn records
//! nothing, one told to record leaves one failed attempt), a lockout's refusal pending the same
//! way (recorded as refused, as before), and a proof refused once a reset replaced the hash.
//! Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::limits::ACCOUNT_MAX_FAILURES;
use erpcraft_auth::password::Password;
use erpcraft_auth::user::{NewUser, UserType};
use erpcraft_auth::{
    AuthError, AuthService, CredentialRefusal, CurrentPassword, PasswordCheck, PendingRefusal,
    Principal, TenantId, UserId, VerifiedPassword,
};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Executor};

use common::{APP_ROLE, TENANT, TestDb, begin_for};

const SEEDED_TENANT: TenantId = TenantId(TENANT);
const EMAIL: &str = "ana@example.com";
const PASSWORD: &str = "correct horse battery staple";
const WRONG_PASSWORD: &str = "correct horse battery stapler";
const NEW_PASSWORD: &str = "a much longer and newer passphrase";
const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));

/// A migrated database, the service over it as the application role, and Ana, a user with
/// `PASSWORD`.
struct Fixture {
    db: TestDb,
    app_pool: PgPool,
    auth: AuthService,
    ana: Principal,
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
        let auth = AuthService::new(app_pool.clone(), Arc::new(SystemClock)).expect("start");
        let new_user = NewUser {
            email: EMAIL,
            full_name: "Ana Lopez",
            language: None,
            time_zone: None,
            user_type: UserType::Staff,
        };
        let user = auth.create_user(SEEDED_TENANT, &new_user).await.expect("create the user");
        let password = Password::new(PASSWORD.to_owned());
        auth.set_password(SEEDED_TENANT, user, password).await.expect("set the password");
        let ana = Principal { tenant_id: SEEDED_TENANT, user_id: user };
        Self { db, app_pool, auth, ana }
    }

    async fn finish(self) {
        self.app_pool.close().await;
        self.db.drop_db().await;
    }

    /// Checks `who`'s current password, typed as `password`, from `ADDRESS`.
    async fn check(&self, who: Principal, password: &str) -> Result<PasswordCheck, AuthError> {
        let password = Password::new(password.to_owned());
        let check = CurrentPassword { principal: who, password, client_address: ADDRESS };
        self.auth.check_current_password(check).await
    }

    /// Ana's current password checked as `password`, which must be right.
    async fn verified(&self, password: &str) -> VerifiedPassword {
        match self.check(self.ana, password).await.unwrap() {
            PasswordCheck::Verified(proof) => proof,
            PasswordCheck::Refused(pending) => panic!("refused: {pending:?}"),
        }
    }

    /// Ana's current password checked as `password`, which must be refused (wrong, or a limit).
    async fn refused(&self, password: &str) -> PendingRefusal {
        match self.check(self.ana, password).await.unwrap() {
            PasswordCheck::Refused(pending) => pending,
            PasswordCheck::Verified(_) => panic!("{password} was verified"),
        }
    }

    /// The failed sign-in attempts recorded on Ana's email.
    async fn failures(&self) -> i64 {
        self.attempts("failed").await
    }

    /// The sign-in attempts recorded on Ana's email with `outcome`.
    async fn attempts(&self, outcome: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM sign_in_attempts WHERE email = $1 AND outcome = $2",
        )
        .bind(EMAIL)
        .bind(outcome)
        .fetch_one(&self.db.pool)
        .await
        .unwrap()
    }
}

fn is_wrong_password(error: &AuthError) -> bool {
    matches!(error, AuthError::InvalidCredentials(CredentialRefusal::WrongPassword))
}

#[tokio::test]
async fn a_wrong_current_password_is_recorded_only_when_the_caller_says_so() {
    let f = Fixture::new().await;

    drop(f.refused(WRONG_PASSWORD).await);
    assert_eq!(f.failures().await, 0, "dropped undecided: rolled back");
    f.refused(WRONG_PASSWORD).await.withdraw().await.unwrap();
    assert_eq!(f.failures().await, 0, "withdrawn: rolled back");
    let pending = f.refused(WRONG_PASSWORD).await;
    assert_eq!(pending.credential_refusal(), Some(CredentialRefusal::WrongPassword));
    assert!(!pending.is_limit());
    let error = pending.record().await;

    assert!(is_wrong_password(&error), "{error:?}");
    assert_eq!(f.failures().await, 1);
    f.finish().await;
}

#[tokio::test]
async fn wrong_current_passwords_lock_the_account_and_a_password_change_clears_nothing() {
    let f = Fixture::new().await;
    for _ in 1..ACCOUNT_MAX_FAILURES {
        let error = f.refused(WRONG_PASSWORD).await.record().await;
        assert!(is_wrong_password(&error), "{error:?}");
    }
    // A right one and a password change record nothing, so the failures before them still count.
    assert_eq!(f.verified(PASSWORD).await.principal(), f.ana);
    let new_password = Password::new(NEW_PASSWORD.to_owned());
    f.auth.set_password(SEEDED_TENANT, f.ana.user_id, new_password).await.unwrap();
    let stale = f.refused(PASSWORD).await.record().await;
    assert!(is_wrong_password(&stale), "{stale:?}");
    assert_eq!(f.failures().await, i64::from(ACCOUNT_MAX_FAILURES));

    // Locked: refused as a sign-in is, though the password given is right.
    let right = f.refused(NEW_PASSWORD).await.record().await;
    assert!(matches!(right, AuthError::AccountLocked { .. }), "{right:?}");
    let nobody = Principal { tenant_id: SEEDED_TENANT, user_id: UserId(i64::MAX) };
    let missing = f.check(nobody, PASSWORD).await;
    assert!(matches!(missing, Err(AuthError::NotFound)), "{missing:?}");
    f.finish().await;
}

#[tokio::test]
async fn a_limit_refusal_is_recorded_only_when_the_caller_says_so_and_then_as_before() {
    let f = Fixture::new().await;
    for _ in 0..ACCOUNT_MAX_FAILURES {
        let error = f.refused(WRONG_PASSWORD).await.record().await;
        assert!(is_wrong_password(&error), "{error:?}");
    }

    // Locked now: even the right password is refused by the lockout, pending like the others.
    drop(f.refused(PASSWORD).await);
    assert_eq!(f.attempts("refused").await, 0, "dropped undecided: rolled back");
    let withdrawn = f.refused(PASSWORD).await;
    assert!(withdrawn.is_limit());
    assert_eq!(withdrawn.credential_refusal(), None);
    withdrawn.withdraw().await.unwrap();
    assert_eq!(f.attempts("refused").await, 0, "withdrawn: rolled back");
    let error = f.refused(PASSWORD).await.record().await;

    assert!(matches!(error, AuthError::AccountLocked { .. }), "{error:?}");
    assert_eq!(f.attempts("refused").await, 1, "recorded as refused, as before");
    assert_eq!(f.failures().await, i64::from(ACCOUNT_MAX_FAILURES), "and not as a failure");
    f.finish().await;
}

#[tokio::test]
async fn a_proof_of_the_current_password_no_longer_holds_once_it_was_reset() {
    let f = Fixture::new().await;
    let target = (SEEDED_TENANT, f.ana.user_id);
    let proof = f.verified(PASSWORD).await;
    let mut tx = begin_for(&f.app_pool, TENANT).await;
    f.auth.ensure_password_unchanged_on(&mut tx, target, &proof).await.unwrap();
    tx.rollback().await.unwrap();
    let reset = Password::new("a reset by an administrator, long".to_owned());
    f.auth.set_password(SEEDED_TENANT, f.ana.user_id, reset).await.unwrap();

    let mut tx = begin_for(&f.app_pool, TENANT).await;
    let held = f.auth.ensure_password_unchanged_on(&mut tx, target, &proof).await;
    tx.rollback().await.unwrap();

    assert!(held.as_ref().is_err_and(is_wrong_password), "{held:?}");
    f.finish().await;
}
