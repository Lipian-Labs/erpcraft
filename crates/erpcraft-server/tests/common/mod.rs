// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the server's Postgres test binaries: a freshly migrated database per test (from
//! erpcraft-db's own test helper, included unchanged), the app over it acting as the application
//! role, users with roles and API keys, and requests driven through the router in-process
//! (`tower::ServiceExt::oneshot`, no sockets) from one fixed client address.
//!
//! Needs `ERPCRAFT_TEST_DATABASE_URL`, as erpcraft-db's tests do.
// Each test binary uses only part of this module.
#![allow(dead_code, unused_imports)]

#[path = "../../../erpcraft-db/tests/common/mod.rs"]
pub mod db;
pub mod mcp;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use erpcraft_api::{IDEMPOTENCY_KEY_HEADER, REQUEST_ID_HEADER, encode_tenant_name};
use erpcraft_auth::clock::{Clock, SystemClock, Timestamp};
use erpcraft_auth::password::Password;
use erpcraft_auth::user::{NewUser, UserType};
use erpcraft_auth::{AgentKeyId, AuthService, Principal, TenantId};
use erpcraft_files::ObjectContentStore;
use erpcraft_server::{AppState, Config, PoolSettings, TENANT_HEADER, app, connect_lazy};
use serde_json::Value;
use sqlx::postgres::PgPool;
use tower::ServiceExt;

pub use db::{APP_ROLE, COMPANY, OTHER_COMPANY, TENANT, TestDb};

/// The seeded tenant's name (erpcraft-db's `common::seed`), as sign-in's body carries it.
pub const TENANT_NAME: &str = "Test tenant";

/// The seeded tenant's name as the tenant header carries it: percent-encoded (`Test%20tenant`).
pub fn tenant_header() -> String {
    encode_tenant_name(TENANT_NAME)
}

/// The address every test request comes from.
pub const CLIENT: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 40_000);

/// Every test user's password.
pub const PASSWORD: &str = "correct horse battery staple";

/// The seeded United States, by the name its record has.
pub const US: &str = "United States of America (the)";

/// A migrated, seeded database and the app over it.
pub struct Fixture {
    pub db: TestDb,
    /// The app's pool, acting as the application role.
    pub pool: PgPool,
    pub auth: AuthService,
    pub router: Router,
    /// The app's state, for what a test drives directly (the change feed's shutdown).
    pub state: AppState,
}

/// The system clock moved forward by a fixed amount, so a time measured against the wrong
/// clock shows.
pub struct AheadClock(pub Duration);

impl Clock for AheadClock {
    fn now(&self) -> Timestamp {
        SystemClock.now().checked_add(self.0).expect("the time stays in range")
    }
}

/// A user made by a test, and the API key it sends.
#[derive(Debug, Clone)]
pub struct User {
    pub principal: Principal,
    pub email: String,
    pub api_key: String,
    /// The tenant's name, as sign-in and the tenant header carry it.
    pub tenant_name: String,
}

/// A response, its body read as JSON (`Value::Null` when empty).
#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Reply {
    /// The envelope's error code, if it has one.
    pub fn code(&self) -> Option<&str> {
        self.body.pointer("/error/code").and_then(Value::as_str)
    }

    /// The envelope's request id.
    pub fn meta_request_id(&self) -> Option<&str> {
        self.body.pointer("/meta/request_id").and_then(Value::as_str)
    }

    /// A header's text.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// Checks the envelope's request id is the response header's.
    pub fn assert_request_id_matches(&self) {
        let header = self.header(REQUEST_ID_HEADER).expect("every response has a request id");
        assert_eq!(self.meta_request_id(), Some(header), "{self:?}");
    }
}

impl Fixture {
    pub async fn new() -> Self {
        Self::with_config(Config::default()).await
    }

    pub async fn with_config(config: Config) -> Self {
        Self::with_clock(config, Arc::new(SystemClock)).await
    }

    /// The app reading the time from `clock`; the fixture's own sign-in service (which makes
    /// users and keys) keeps the system clock.
    pub async fn with_clock(config: Config, clock: Arc<dyn Clock>) -> Self {
        Self::build(config, clock, test_pool_settings()).await
    }

    /// Like [`Fixture::with_config`], with the app's pool following `settings` (its role is
    /// always the application role).
    pub async fn with_pool(config: Config, settings: PoolSettings) -> Self {
        Self::build(config, Arc::new(SystemClock), settings).await
    }

    /// Like [`Fixture::with_config`], with attachments' content kept in `store` (a test's
    /// in-memory one, shared with the test through its clone).
    pub async fn with_content_store(config: Config, store: ObjectContentStore) -> Self {
        let db = TestDb::new().await;
        let pool = app_pool(&db, test_pool_settings());
        let state =
            AppState::with_content_store(pool.clone(), config, store).expect("build the app state");
        Self::over(db, pool, state)
    }

    async fn build(config: Config, clock: Arc<dyn Clock>, settings: PoolSettings) -> Self {
        let db = TestDb::new().await;
        let pool = app_pool(&db, settings);
        let state = AppState::with_clock(pool.clone(), clock, config).expect("build the app state");
        Self::over(db, pool, state)
    }

    /// The fixture of `state`, built over `pool` on `db`.
    fn over(db: TestDb, pool: PgPool, state: AppState) -> Self {
        let auth = AuthService::new(pool.clone(), Arc::new(SystemClock)).expect("start auth");
        let router = app(state.clone()).layer(MockConnectInfo(CLIENT));
        Self { db, pool, auth, router, state }
    }

    pub async fn finish(self) {
        self.pool.close().await;
        self.db.drop_db().await;
    }

    /// A user of the seeded tenant with `roles` (by name), a password and an API key.
    pub async fn user(&self, email: &str, roles: &[&str]) -> User {
        self.user_in((TENANT, TENANT_NAME), (email, roles)).await
    }

    /// A user of tenant `id` named `name` with `roles` (by name, the tenant's own), a password and
    /// an API key. Set up through the fixture's sign-in service, which sets the tenant on each of
    /// its transactions, and the superuser's pool for the roles.
    pub async fn user_in(&self, (id, name): (i64, &str), (email, roles): (&str, &[&str])) -> User {
        let tenant = TenantId(id);
        let new_user = NewUser {
            email,
            full_name: "Test User",
            language: None,
            time_zone: None,
            user_type: UserType::Staff,
        };
        let user_id = self.auth.create_user(tenant, &new_user).await.expect("create the user");
        self.auth
            .set_password(tenant, user_id, Password::new(PASSWORD.to_owned()))
            .await
            .expect("set the password");
        for (idx, role) in (1_i32..).zip(roles) {
            sqlx::query(
                "INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
                 SELECT $1, $2, $3, id FROM \"role\" WHERE tenant_id = $1 AND role_name = $4",
            )
            .bind(id)
            .bind(user_id.0)
            .bind(idx)
            .bind(*role)
            .execute(&self.db.pool)
            .await
            .expect("give the role");
        }
        let key = self.auth.create_api_key(tenant, user_id, "tests").await.expect("make a key");
        User {
            principal: Principal { tenant_id: tenant, user_id },
            email: email.to_owned(),
            api_key: key.key.expose().to_owned(),
            tenant_name: name.to_owned(),
        }
    }

    /// Takes every role from `user`.
    pub async fn remove_roles(&self, user: &User) {
        sqlx::query("DELETE FROM user__roles WHERE tenant_id = $1 AND parent = $2")
            .bind(TENANT)
            .bind(user.principal.user_id.0)
            .execute(&self.db.pool)
            .await
            .expect("take the roles");
    }

    /// The sign-in service on the database owner's pool, which alone may write agent keys, as the
    /// set-up program does.
    fn owner_auth(&self) -> AuthService {
        AuthService::new(self.db.pool.clone(), Arc::new(SystemClock)).expect("start auth")
    }

    /// An agent key of `user`, which may write if `may_write`: its id and its text.
    pub async fn agent_key(&self, user: &User, may_write: bool) -> (AgentKeyId, String) {
        let Principal { tenant_id, user_id } = user.principal;
        let made = self.owner_auth().create_agent_key(tenant_id, user_id, "tests", may_write).await;
        let made = made.expect("make an agent key");
        (made.id, made.key.expose().to_owned())
    }

    /// Revokes agent key `key` of the seeded tenant.
    pub async fn revoke_agent_key(&self, key: AgentKeyId) {
        let revoked = self.owner_auth().revoke_agent_key(TenantId(TENANT), key).await;
        revoked.expect("revoke the agent key");
    }

    /// Restricts `user` to company `company`, wherever companies appear.
    pub async fn restrict_to_company(&self, user: &User, company: i64) {
        sqlx::query(
            "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
             VALUES ($1, md5(random()::text), $2, 'company', $3)",
        )
        .bind(TENANT)
        .bind(user.principal.user_id.0)
        .bind(company)
        .execute(&self.db.pool)
        .await
        .expect("add the user permission");
    }

    /// The id of the seeded tenant's company named `name`.
    pub async fn company_id(&self, name: &str) -> Option<i64> {
        sqlx::query_scalar("SELECT id FROM company WHERE tenant_id = $1 AND name = $2")
            .bind(TENANT)
            .bind(name)
            .fetch_optional(&self.db.pool)
            .await
            .expect("look the company up")
    }

    /// Sends `request` through the router.
    pub async fn send(&self, request: Request<Body>) -> Reply {
        send_to(&self.router, request).await
    }

    /// `method` on `uri` as `user`, with `body` as JSON and an idempotency key if given.
    pub async fn call(
        &self,
        user: &User,
        (method, uri): (Method, &str),
        body: Option<&Value>,
    ) -> Reply {
        self.send(request(Some(user), (method, uri), (body, None))).await
    }

    /// A write as `user` with idempotency key `key`.
    pub async fn write(
        &self,
        user: &User,
        (method, uri): (Method, &str),
        (body, key): (Option<&Value>, &str),
    ) -> Reply {
        self.send(request(Some(user), (method, uri), (body, Some(key)))).await
    }
}

/// The app pool's settings in tests: four connections.
fn test_pool_settings() -> PoolSettings {
    PoolSettings {
        max_connections: NonZeroU32::new(4).expect("4 is not zero"),
        ..PoolSettings::default()
    }
}

/// The app's pool over `db`, following `settings`, acting as the application role.
fn app_pool(db: &TestDb, settings: PoolSettings) -> PgPool {
    let settings = PoolSettings { role: Some(APP_ROLE.to_owned()), ..settings };
    connect_lazy(db.admin.clone().database(&db.name), &settings)
}

/// Sends `request` through `router` and reads the reply.
pub async fn send_to(router: &Router, request: Request<Body>) -> Reply {
    let response = router.clone().oneshot(request).await.expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes =
        axum::body::to_bytes(response.into_body(), usize::MAX).await.expect("read the body");
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("every body is JSON")
    };
    Reply { status, headers, body }
}

/// A request to `uri`: as `user` (bearer key and tenant header) if given, with `body` as JSON
/// and idempotency key `key` if given.
pub fn request(
    user: Option<&User>,
    (method, uri): (Method, &str),
    (body, key): (Option<&Value>, Option<&str>),
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(user) = user {
        builder = builder
            .header(header::AUTHORIZATION, format!("Bearer {}", user.api_key))
            .header(TENANT_HEADER, encode_tenant_name(&user.tenant_name));
    }
    if let Some(key) = key {
        builder = builder.header(IDEMPOTENCY_KEY_HEADER, key);
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(value).expect("write the body"))
        }
        None => Body::empty(),
    };
    builder.body(body).expect("build the request")
}

/// Serves `fixture`'s app on a free port of this machine and returns its address.
pub async fn serve(fixture: &Fixture) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind a free port");
    let address = listener.local_addr().expect("the bound address");
    let service = fixture.router.clone().into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await.expect("serve") });
    address
}
