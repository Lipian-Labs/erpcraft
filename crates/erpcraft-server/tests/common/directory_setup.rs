// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the tests of signing in through a directory: the app with the seeded tenant's
//! directory set up, and the fake directory itself (from erpcraft-directory's own tests, included
//! unchanged), playing Active Directory over LDAPS with a CA of its own.
//!
//! The directory's settings are written as the set-up program writes them: through
//! erpcraft-auth's `set_sign_in_directory_on`, as the tables' owner.
// Each test binary uses only part of this module.
#![allow(dead_code)]

#[path = "../../../erpcraft-directory/tests/common/mod.rs"]
pub mod fake;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, header};
use erpcraft_api::{DIRECTORY_SIGN_IN_PATH, SIGN_IN_METHODS_PATH};
use erpcraft_auth::clock::{Clock, SystemClock};
use erpcraft_auth::{
    AuthService, DirectoryKind, DirectorySecurity, NewSignInDirectory, ProviderSet, TenantId,
    begin_for_tenant,
};
use erpcraft_server::{Config, SignInConfig, TENANT_HEADER};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{Fixture, Reply, TENANT, TENANT_NAME, User, request, tenant_header};
use fake::{FakeDirectory, FakeEntry, FakeKind};

/// The service account password's secret, and the CA certificates' file.
pub const SECRET_NAME: &str = "example-ldap";
pub const CA_NAME: &str = "example-ca";

/// The name a person sees on the sign-in form.
pub const LABEL: &str = "Example directory";

/// Ana: her entry's stable id (a GUID, as Active Directory's are written), her directory name
/// and password; her mail is `ana@example.com`, her ERPCraft user's email.
pub const ANA_ID: &str = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
pub const ANA: &str = "ana";
pub const ANA_EMAIL: &str = "ana@example.com";
pub const ANA_PASSWORD: &str = "ana-directory-password";

/// Bea, another person of the same directory.
pub const BEA_ID: &str = "6fa459ea-ee8a-3ca4-894e-db77e160355e";
pub const BEA: &str = "bea";

/// The issuer of the fake's base.
pub const ISSUER: &str = "ldap:dc=example,dc=com";

/// The app, the fake directory, and the secrets folder the app reads.
pub struct DirectoryStage {
    pub fixture: Fixture,
    pub directory: FakeDirectory,
    pub secrets: TempDir,
    /// Erpcraft-auth as the tables' owner, which writes the settings.
    pub owner: AuthService,
}

impl DirectoryStage {
    /// The seeded tenant's directory is the fake, with Ana in it.
    pub async fn new() -> Self {
        let directory = FakeDirectory::start(FakeKind::ActiveDirectory).await;
        let servers = vec![directory.server()];
        Self::with(directory, &servers).await
    }

    /// The seeded tenant's directory is the fake, with Ana in it, and the app reads the time from
    /// `clock` (a test's fake one).
    pub async fn with_clock(clock: Arc<dyn Clock>) -> Self {
        let directory = FakeDirectory::start(FakeKind::ActiveDirectory).await;
        let servers = vec![directory.server()];
        Self::build(directory, &servers, clock).await
    }

    /// The seeded tenant's directory is `directory`, at `servers`, with Ana in it.
    pub async fn with(directory: FakeDirectory, servers: &[String]) -> Self {
        Self::build(directory, servers, Arc::new(SystemClock)).await
    }

    /// The seeded tenant's directory is `directory`, at `servers`, with Ana in it, and the app
    /// reads the time from `clock`.
    async fn build(directory: FakeDirectory, servers: &[String], clock: Arc<dyn Clock>) -> Self {
        let secrets = tempfile::tempdir().expect("a folder for the secrets");
        let password = format!("{}\n", FakeDirectory::BIND_PASSWORD);
        std::fs::write(secrets.path().join(SECRET_NAME), password).expect("write the secret");
        std::fs::write(secrets.path().join(CA_NAME), directory.ca_pem()).expect("write the CA");
        let sign_in = SignInConfig { public_url: None, secrets_dir: Some(secrets.path().into()) };
        let fixture = Fixture::with_clock(Config { sign_in, ..Config::default() }, clock).await;
        let owner = AuthService::new(fixture.db.pool.clone(), Arc::new(SystemClock));
        let owner = owner.expect("start auth as the owner");
        directory.put(FakeEntry::active(ANA_ID, ANA, ANA_PASSWORD));
        let stage = Self { fixture, directory, secrets, owner };
        stage.set_directory(servers, FakeDirectory::BASE_DN).await;
        stage
    }

    pub async fn finish(self) {
        self.directory.stop();
        self.fixture.finish().await;
    }

    /// Sets the seeded tenant's directory: the fake's settings, at `servers` below `base_dn`.
    pub async fn set_directory(&self, servers: &[String], base_dn: &str) -> ProviderSet {
        let new = NewSignInDirectory {
            kind: DirectoryKind::ActiveDirectory,
            security: DirectorySecurity::Ldaps,
            servers,
            base_dn,
            bind_dn: FakeDirectory::BIND_DN,
            secret_name: SECRET_NAME,
            ca_name: Some(CA_NAME),
            label: Some(LABEL),
        };
        // As erpcraft-admin does: the owner's transaction sets the tenant too (#21).
        let begun = begin_for_tenant(&self.fixture.db.pool, TenantId(TENANT)).await;
        let mut tx = begun.expect("begin");
        let set = self.owner.set_sign_in_directory_on(&mut tx, (TenantId(TENANT), &new)).await;
        let set = set.expect("set the directory up");
        tx.commit().await.expect("commit the directory");
        set
    }

    /// `body` posted to `path` without credentials.
    pub async fn post(&self, path: &str, body: &Value) -> Reply {
        self.fixture.send(request(None, (Method::POST, path), (Some(body), None))).await
    }

    /// Signs in at `tenant` as `user_name` with `password`.
    pub async fn sign_in_at(&self, tenant: &str, (user_name, password): (&str, &str)) -> Reply {
        let body = json!({ "tenant": tenant, "user_name": user_name, "password": password });
        self.post(DIRECTORY_SIGN_IN_PATH, &body).await
    }

    /// Signs in at the seeded tenant as `user_name` with `password`.
    pub async fn sign_in(&self, user_name: &str, password: &str) -> Reply {
        self.sign_in_at(TENANT_NAME, (user_name, password)).await
    }

    /// What the seeded tenant offers.
    pub async fn methods(&self) -> Reply {
        self.post(SIGN_IN_METHODS_PATH, &json!({ "tenant": TENANT_NAME })).await
    }

    /// Exchanges `refresh_token` at the seeded tenant.
    pub async fn refresh(&self, refresh_token: &str) -> Reply {
        let body = json!({ "refresh_token": refresh_token });
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/refresh")
            .header(TENANT_HEADER, tenant_header())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body).expect("write the body")))
            .expect("build the request");
        self.fixture.send(request).await
    }

    /// Reads the seeded US dollar with `access_token`: whether the session still opens the API.
    pub async fn read_with(&self, access_token: &str) -> Reply {
        let request = Request::builder()
            .method(Method::GET)
            .uri("/api/v1/currencies/USD")
            .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
            .header(TENANT_HEADER, tenant_header())
            .body(Body::empty())
            .expect("build the request");
        self.fixture.send(request).await
    }

    /// Opens linking for `user` for a week, as an administrator does.
    pub async fn open_linking(&self, user: &User) {
        sqlx::query(
            "INSERT INTO provider_link_windows (tenant_id, user_id, opened_at, expires_at) \
             VALUES ($1, $2, now(), now() + interval '7 days') \
             ON CONFLICT (tenant_id, user_id) DO UPDATE SET expires_at = EXCLUDED.expires_at",
        )
        .bind(user.principal.tenant_id.0)
        .bind(user.principal.user_id.0)
        .execute(&self.fixture.db.pool)
        .await
        .expect("open linking");
    }

    /// Ana's user, linked to her entry by her first sign-in, and that sign-in's session.
    pub async fn ana_signed_in(&self) -> (User, Value) {
        let user = self.fixture.user(ANA_EMAIL, &[]).await;
        self.open_linking(&user).await;
        let reply = self.sign_in(ANA, ANA_PASSWORD).await;
        assert_eq!(reply.status.as_u16(), 200, "{reply:?}");
        (user, reply.body["data"].clone())
    }

    /// Makes `user` a local administrator and turns passwords off for everybody else.
    pub async fn passwords_only_for(&self, user: &User) {
        sqlx::query(
            "INSERT INTO local_administrators (tenant_id, user_id, added_at) \
             VALUES ($1, $2, now())",
        )
        .bind(user.principal.tenant_id.0)
        .bind(user.principal.user_id.0)
        .execute(&self.fixture.db.pool)
        .await
        .expect("add the local administrator");
        sqlx::query("UPDATE sign_in_providers SET password_sign_in = false WHERE tenant_id = $1")
            .bind(user.principal.tenant_id.0)
            .execute(&self.fixture.db.pool)
            .await
            .expect("turn passwords off");
    }

    /// How many binds the fake saw as somebody other than the service account: each one a
    /// password the directory was asked about.
    pub fn people_binds(&self) -> usize {
        let binds = self.directory.binds();
        binds.iter().filter(|dn| dn.as_str() != FakeDirectory::BIND_DN).count()
    }
}
