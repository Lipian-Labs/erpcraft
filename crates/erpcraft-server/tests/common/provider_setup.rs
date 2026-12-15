// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the tests of signing in through a provider: the app with a provider set up for the
//! seeded tenant, the made-up provider itself (from erpcraft-oidc's own tests, included
//! unchanged), and the two that take part in a sign-in: the client and the browser.
//!
//! Every row of the provider tables is written here and nowhere else in the tests, through the
//! owner's pool, as the set-up program writes them.
// Each test binary uses only part of this module.
#![allow(dead_code)]

#[path = "../../../erpcraft-oidc/tests/common/mod.rs"]
pub mod fake;

use std::collections::HashMap;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use erpcraft_api::{
    PROVIDER_CALLBACK_PATH, PROVIDER_FINISH_PATH, PROVIDER_START_PATH, SIGN_IN_METHODS_PATH,
    code_challenge,
};
use erpcraft_auth::clock::{Clock, SystemClock};
use erpcraft_server::{Config, SignInConfig};
use serde_json::{Value, json};
use sqlx::postgres::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use url::Url;

use crate::common::{Fixture, Reply, TENANT, TENANT_NAME, User, request};
use fake::keys::TestKey;
use fake::{CLIENT_ID, FakeProvider};

/// Where browsers reach the server under test.
pub const PUBLIC_URL: &str = "http://127.0.0.1:8080";

/// The client secret's name, and what its file holds (with the line break an editor leaves).
pub const SECRET_NAME: &str = "entra";
pub const SECRET_TEXT: &str = "the-client-secret";

/// The name a person sees on the provider's button.
pub const LABEL: &str = "Example directory";

/// The app and a provider set up for the seeded tenant.
pub struct Stage {
    pub fixture: Fixture,
    pub provider: FakeProvider,
    pub key: TestKey,
    pub secrets: TempDir,
}

/// What came back to the browser.
#[derive(Debug)]
pub struct Page {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

/// The client on a person's machine: what it keeps of one sign-in.
pub struct Client {
    pub state: String,
    pub verifier: String,
    pub port: u16,
}

impl Client {
    /// A client whose state and verifier are made of `letter`, so two of them differ.
    pub fn new(letter: char) -> Self {
        let repeated: String = std::iter::repeat_n(letter, 42).collect();
        Self { state: format!("{repeated}A"), verifier: format!("{repeated}-v"), port: 49_152 }
    }

    /// The query the browser brings to the client's port; it must be this client's.
    pub fn received(&self, page: &Page) -> HashMap<String, String> {
        assert_eq!(page.status, StatusCode::SEE_OTHER, "{page:?}");
        let address = page.headers[header::LOCATION].to_str().expect("a text address");
        let url = Url::parse(address).expect("an address");
        assert_eq!(url.host_str(), Some("127.0.0.1"), "{address}");
        assert_eq!((url.port(), url.path()), (Some(self.port), "/signed-in"), "{address}");
        let mut query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(query.remove("state").as_ref(), Some(&self.state), "{address}");
        query
    }

    /// The word the browser brings to the client for a sign-in that came to nothing.
    pub fn error(&self, page: &Page) -> String {
        let mut query = self.received(page);
        assert!(!query.contains_key("code"), "{query:?}");
        query.remove("error").expect("an error")
    }

    /// The one-time code the browser brings to the client.
    pub fn code(&self, page: &Page) -> String {
        let mut query = self.received(page);
        assert!(!query.contains_key("error"), "{query:?}");
        query.remove("code").expect("a code")
    }
}

impl Stage {
    pub async fn new() -> Self {
        let secrets = tempfile::tempdir().expect("a folder for the secrets");
        let file = secrets.path().join(SECRET_NAME);
        std::fs::write(file, format!("{SECRET_TEXT}\n")).expect("write the secret");
        let sign_in = SignInConfig {
            public_url: Some(PUBLIC_URL.to_owned()),
            secrets_dir: Some(secrets.path().to_path_buf()),
        };
        let fixture = Fixture::with_config(Config { sign_in, ..Config::default() }).await;
        let key = TestKey::es256("key-1");
        let provider = FakeProvider::start(&key).await;
        add_provider(&fixture.db.pool, TENANT, &provider.issuer()).await;
        Self { fixture, provider, key, secrets }
    }

    pub async fn finish(self) {
        self.fixture.finish().await;
    }

    /// `body` posted to `path` without credentials.
    pub async fn post(&self, path: &str, body: &Value) -> Reply {
        self.fixture.send(request(None, (Method::POST, path), (Some(body), None))).await
    }

    /// What the tenant named `tenant` offers.
    pub async fn methods(&self, tenant: &str) -> Reply {
        self.post(SIGN_IN_METHODS_PATH, &json!({ "tenant": tenant })).await
    }

    /// `client` asks to start a sign-in at `tenant`.
    pub async fn start(&self, tenant: &str, client: &Client) -> Reply {
        let body = json!({
            "tenant": tenant,
            "port": client.port,
            "state": client.state,
            "code_challenge": code_challenge(&client.verifier),
        });
        self.post(PROVIDER_START_PATH, &body).await
    }

    /// Starts a sign-in, which must work: what the browser brings to the provider.
    pub async fn at_provider(&self, tenant: &str, client: &Client) -> HashMap<String, String> {
        let reply = self.start(tenant, client).await;
        assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
        let address = reply.body["data"]["authorization_url"].as_str().expect("an address");
        assert!(address.starts_with(&self.provider.issuer()), "{address}");
        let url = Url::parse(address).expect("an address");
        url.query_pairs().into_owned().collect()
    }

    /// The claims of a good token for the sign-in the browser brought as `asked`.
    pub fn claims(&self, asked: &HashMap<String, String>) -> Value {
        let now = SystemClock.now().unix_micros() / 1_000_000;
        self.provider.claims(&asked["nonce"], now)
    }

    /// The provider sends the browser back with `query`.
    pub async fn callback(&self, query: &[(&str, &str)]) -> Page {
        let mut url = Url::parse(PUBLIC_URL).expect("an address");
        url.set_path(PROVIDER_CALLBACK_PATH);
        url.query_pairs_mut().extend_pairs(query);
        let target = format!("{}?{}", url.path(), url.query().unwrap_or_default());
        self.browse(Method::GET, &target).await
    }

    /// The browser asks the server for `target`.
    pub async fn browse(&self, method: Method, target: &str) -> Page {
        let request = Request::builder().method(method).uri(target).body(Body::empty());
        let request = request.expect("build the request");
        let response = self.fixture.router.clone().oneshot(request).await.expect("an answer");
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.expect("read the body");
        let body = String::from_utf8(bytes.to_vec()).expect("text");
        Page { status: parts.status, headers: parts.headers, body }
    }

    /// The person signs in at the provider, which vouches for `claims`, and comes back.
    pub async fn return_with(&self, asked: &HashMap<String, String>, claims: &Value) -> Page {
        self.provider.grant(&self.key.token(claims));
        self.callback(&[("state", asked["state"].as_str()), ("code", "the-providers-code")]).await
    }

    /// `client` exchanges the one-time `code` at `tenant`.
    pub async fn exchange(&self, tenant: &str, client: &Client, code: &str) -> Reply {
        let body = json!({ "tenant": tenant, "code": code, "code_verifier": client.verifier });
        self.post(PROVIDER_FINISH_PATH, &body).await
    }

    /// A whole sign-in at the seeded tenant, the good claims changed by `change`: what the
    /// browser brings back.
    pub async fn sign_in(&self, client: &Client, change: impl FnOnce(&mut Value)) -> Page {
        let asked = self.at_provider(TENANT_NAME, client).await;
        let mut claims = self.claims(&asked);
        change(&mut claims);
        self.return_with(&asked, &claims).await
    }

    /// Links `user` to `subject` at the provider, as a first sign-in does: while linking is open
    /// for the user, which the database asks for and the link ends.
    pub async fn link(&self, user: &User, subject: &str) {
        self.open_linking(user, 1).await;
        sqlx::query(
            "INSERT INTO provider_links (tenant_id, user_id, issuer, subject, linked_at) \
             VALUES ($1, $2, $3, $4, now())",
        )
        .bind(user.principal.tenant_id.0)
        .bind(user.principal.user_id.0)
        .bind(self.provider.issuer())
        .bind(subject)
        .execute(&self.fixture.db.pool)
        .await
        .expect("link the user");
        sqlx::query("DELETE FROM provider_link_windows WHERE tenant_id = $1 AND user_id = $2")
            .bind(user.principal.tenant_id.0)
            .bind(user.principal.user_id.0)
            .execute(&self.fixture.db.pool)
            .await
            .expect("close linking");
    }

    /// Opens linking for `user` until `days` from now (a past time when negative).
    pub async fn open_linking(&self, user: &User, days: i32) {
        sqlx::query(
            "INSERT INTO provider_link_windows (tenant_id, user_id, opened_at, expires_at) \
             VALUES ($1, $2, now() - interval '30 days', now() + make_interval(days => $3))",
        )
        .bind(user.principal.tenant_id.0)
        .bind(user.principal.user_id.0)
        .bind(days)
        .execute(&self.fixture.db.pool)
        .await
        .expect("open linking");
    }

    /// Makes `user` a local administrator and turns passwords off for everybody else.
    pub async fn passwords_only_for(&self, user: &User) {
        sqlx::query("INSERT INTO local_administrators (tenant_id, user_id, added_at) VALUES ($1, $2, now())")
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
}

/// Sets up `issuer` as the provider of `tenant`, the person's id being their `oid`.
pub async fn add_provider(owner: &PgPool, tenant: i64, issuer: &str) {
    sqlx::query(
        "INSERT INTO sign_in_providers \
         (tenant_id, kind, issuer, client_id, secret_name, label, subject_claim, \
          password_sign_in) \
         VALUES ($1, 'oidc', $2, $3, $4, $5, 'oid', true)",
    )
    .bind(tenant)
    .bind(issuer)
    .bind(CLIENT_ID)
    .bind(SECRET_NAME)
    .bind(LABEL)
    .execute(owner)
    .await
    .expect("set the provider up");
}

/// Removes the provider of `tenant`.
pub async fn remove_provider(owner: &PgPool, tenant: i64) {
    sqlx::query("DELETE FROM sign_in_providers WHERE tenant_id = $1")
        .bind(tenant)
        .execute(owner)
        .await
        .expect("remove the provider");
}
