// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the two test binaries about signing in through a provider (`sign_in_providers`,
//! `local_administrators`): a migrated database with a user, erpcraft-auth's service as the
//! tables' owner and as the application role, a clock the tests move, and the steps of a sign-in
//! as the server takes them.
// Each test binary compiles this module and uses only part of it.
#![allow(dead_code)]

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use erpcraft_auth::clock::{Clock, Timestamp};
use erpcraft_auth::password::Password;
use erpcraft_auth::token::IssuedToken;
use erpcraft_auth::user::{NewUser, UserType};
use erpcraft_auth::{
    AuthError, AuthService, BeginProviderSignIn, CredentialRefusal, FinishProvider,
    NewSignInProvider, PendingProviderSignIn, ProviderIdentity, ProviderSet, SecondFactor,
    SessionTokens, SignIn, TenantId, TokenRefusal, UserId,
};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Executor, Postgres, Transaction};

use crate::common::{APP_ROLE, TENANT, TestDb, begin_for};

/// 2026-12-10T00:00:00Z, where every test's clock starts.
const START: i64 = 1_796_860_800_000_000;
pub const HERE: TenantId = TenantId(TENANT);
pub const EMAIL: &str = "ana@example.com";
pub const OTHER_EMAIL: &str = "ben@example.com";
pub const PASSWORD: &str = "correct horse battery staple";
pub const ISSUER: &str = "https://id.example";
pub const OTHER_ISSUER: &str = "https://login.example";
pub const SUBJECT: &str = "account-1";
pub const OTHER_SUBJECT: &str = "account-2";
pub const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
pub const A_WEEK: Duration = Duration::from_hours(168);
/// The client's verifier and its state: 43 characters of base64url.
pub const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
pub const CLIENT_STATE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const PORT: u16 = 49_152;

/// A clock the test moves by hand.
pub struct FakeClock(AtomicI64);

impl FakeClock {
    pub fn advance(&self, by: Duration) {
        self.0.fetch_add(i64::try_from(by.as_micros()).unwrap(), Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_micros(self.0.load(Ordering::SeqCst))
    }
}

/// A migrated database with one user, the service as the owner and as the application.
pub struct Fixture {
    pub db: TestDb,
    pub app_pool: PgPool,
    pub clock: Arc<FakeClock>,
    pub owner: AuthService,
    pub app: AuthService,
    /// The user with [`EMAIL`] and [`PASSWORD`].
    pub user: UserId,
}

impl Fixture {
    pub async fn new() -> Self {
        let db = TestDb::new().await;
        let app_pool = PgPoolOptions::new()
            .max_connections(4)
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
        let owner = AuthService::new(db.pool.clone(), clock.clone()).expect("the owner's service");
        let app = AuthService::new(app_pool.clone(), clock.clone()).expect("the app's service");
        let user = add_user(&owner, EMAIL).await;
        Self { db, app_pool, clock, owner, app, user }
    }

    /// As [`Fixture::new`], with a provider at [`ISSUER`].
    pub async fn with_provider() -> Self {
        let f = Self::new().await;
        f.set_provider(ISSUER).await;
        f
    }

    /// As [`Fixture::with_provider`], with linking open for the user for a week.
    pub async fn with_open_link() -> Self {
        let f = Self::with_provider().await;
        f.open_link(f.user).await;
        f
    }

    pub async fn finish(self) {
        self.app_pool.close().await;
        self.db.drop_db().await;
    }

    /// A transaction as the owner (the superuser pool) acting for [`HERE`], as the server begins
    /// one: the guarded functions the `_on` methods call refuse any other.
    pub async fn owner_tx(&self) -> Transaction<'static, Postgres> {
        begin_for(&self.db.pool, TENANT).await
    }

    /// A transaction as the application role acting for [`HERE`].
    pub async fn app_tx(&self) -> Transaction<'static, Postgres> {
        begin_for(&self.app_pool, TENANT).await
    }

    /// Another user of the tenant, with [`PASSWORD`].
    pub async fn add_user(&self, email: &str) -> UserId {
        add_user(&self.owner, email).await
    }

    pub async fn set_provider(&self, issuer: &str) -> ProviderSet {
        let new = NewSignInProvider {
            issuer,
            client_id: "erpcraft",
            secret_name: "acme",
            label: Some("Acme account"),
        };
        let mut tx = self.owner_tx().await;
        let set = self.owner.set_sign_in_provider_on(&mut tx, (HERE, &new)).await;
        tx.commit().await.unwrap();
        set.expect("set the provider")
    }

    pub async fn open_link(&self, user: UserId) {
        let mut tx = self.owner_tx().await;
        let opened = self.owner.open_provider_link_on(&mut tx, (HERE, user), A_WEEK).await;
        opened.expect("open linking");
        tx.commit().await.unwrap();
    }

    /// Makes `user` a System Manager and a local administrator.
    pub async fn add_local_admin(&self, user: UserId) {
        make_system_manager(&self.db.pool, user).await;
        let mut tx = self.owner_tx().await;
        let added = self.owner.add_local_administrator_on(&mut tx, (HERE, user)).await;
        assert!(added.expect("add the local administrator"));
        tx.commit().await.unwrap();
    }

    /// Takes `user` off the list in a transaction of its own.
    pub async fn remove_local_admin(&self, user: UserId) -> Result<bool, AuthError> {
        let mut tx = self.owner_tx().await;
        let removed = self.owner.remove_local_administrator_on(&mut tx, (HERE, user)).await?;
        tx.commit().await.unwrap();
        Ok(removed)
    }

    /// Turns password sign-in on or off in a transaction of its own.
    pub async fn set_passwords(&self, is_allowed: bool) -> Result<bool, AuthError> {
        let mut tx = self.owner_tx().await;
        let changed = self.owner.set_password_sign_in_on(&mut tx, (HERE, is_allowed)).await?;
        tx.commit().await.unwrap();
        Ok(changed)
    }

    /// Begins a sign-in and brings it back, giving what the server goes on with.
    pub async fn come_back(&self) -> PendingProviderSignIn {
        let started = self.app.begin_provider_sign_in(HERE, begin(PORT)).await.expect("begin");
        self.app.take_provider_sign_in(&started.state).await.expect("take")
    }

    /// The one-time code for `identity`, from a sign-in of its own.
    pub async fn code_for(&self, identity: &ProviderIdentity) -> Result<IssuedToken, AuthError> {
        let pending = self.come_back().await;
        self.app.accept_provider_identity(&pending, identity).await
    }

    /// Exchanges `code` with `verifier`.
    pub async fn exchange(
        &self,
        (code, code_verifier): (&str, &str),
    ) -> Result<SessionTokens, AuthError> {
        let finish = FinishProvider { code, code_verifier, client_address: ADDRESS };
        self.app.finish_provider_sign_in(HERE, finish).await
    }

    /// The whole sign-in of `identity`.
    pub async fn sign_in_as(
        &self,
        identity: &ProviderIdentity,
    ) -> Result<SessionTokens, AuthError> {
        let code = self.code_for(identity).await?;
        self.exchange((code.expose(), VERIFIER)).await
    }

    /// A sign-in with `email` and [`PASSWORD`].
    pub async fn sign_in_with_password(&self, email: &str) -> Result<SessionTokens, AuthError> {
        let password = Password::new(PASSWORD.to_owned());
        let (client_address, second_factor) = (ADDRESS, SecondFactor::NONE);
        self.app.sign_in(HERE, SignIn { email, password, client_address, second_factor }).await
    }
}

async fn add_user(owner: &AuthService, email: &str) -> UserId {
    let new_user = NewUser {
        email,
        full_name: "A User",
        language: None,
        time_zone: None,
        user_type: UserType::Staff,
    };
    let user = owner.create_user(HERE, &new_user).await.expect("create the user");
    let password = Password::new(PASSWORD.to_owned());
    owner.set_password(HERE, user, password).await.expect("set the password");
    user
}

/// Gives `user` the System Manager role.
pub async fn make_system_manager(pool: &PgPool, user: UserId) {
    sqlx::query(
        "INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
         SELECT tenant_id, $2, 1, id FROM \"role\" \
          WHERE tenant_id = $1 AND role_name = 'System Manager'",
    )
    .bind(HERE.0)
    .bind(user.0)
    .execute(pool)
    .await
    .expect("give the role");
}

/// The client's side of a sign-in, returning to `return_port`.
pub fn begin(return_port: u16) -> BeginProviderSignIn<'static> {
    // The S256 challenge of `VERIFIER` (RFC 7636, appendix B).
    let client_challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    BeginProviderSignIn {
        issuer: ISSUER,
        client_challenge,
        client_state: CLIENT_STATE,
        return_port,
    }
}

/// The account `subject` at [`ISSUER`], with `email` verified if there is one.
pub fn identity(subject: &str, email: Option<&str>) -> ProviderIdentity {
    ProviderIdentity {
        issuer: ISSUER.to_owned(),
        subject: subject.to_owned(),
        verified_email: email.map(str::to_owned),
    }
}

/// The refusal inside a token error, or a failure naming what came instead.
pub fn token_refusal<T: std::fmt::Debug>(result: Result<T, AuthError>) -> TokenRefusal {
    match result {
        Err(AuthError::TokenRefused(refusal)) => refusal,
        other => panic!("expected a refused token, got {other:?}"),
    }
}

/// The refusal inside a credentials error, whose text is the one for all.
pub fn credential_refusal<T: std::fmt::Debug>(result: Result<T, AuthError>) -> CredentialRefusal {
    match result {
        Err(error @ AuthError::InvalidCredentials(refusal)) => {
            assert_eq!(error.to_string(), "invalid credentials");
            refusal
        }
        other => panic!("expected refused credentials, got {other:?}"),
    }
}
