// SPDX-License-Identifier: AGPL-3.0-only
//! A made-up OpenID Connect provider on loopback, on a port the system picks: it publishes a
//! document and keys, and answers the code exchange with whatever the test put there. It checks
//! nothing itself; it counts and keeps what it was asked, for the test to look at.
//! `erpcraft-server`'s tests include this folder unchanged.
// Each test binary uses only part of this module.
#![allow(dead_code)]

pub mod keys;
mod rsa_key;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use keys::TestKey;

/// The directory the provider's issuer names, in the form Microsoft Entra ID's does.
pub const DIRECTORY: &str = "8eaef023-2b34-4da1-9baa-8bc8c9d6a490";

/// The application registered at the provider.
pub const CLIENT_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The person who signs in: their `sub`, their `oid` and their email.
pub const SUBJECT: &str = "subject-of-ana";
pub const OBJECT_ID: &str = "object-of-ana";
pub const EMAIL: &str = "ana@example.com";

/// What the provider answers, all of it for the test to change.
pub struct Script {
    /// The published document.
    pub document: Value,
    /// The published keys.
    pub keys: Vec<Value>,
    /// The token endpoint's status and body.
    pub token: (StatusCode, String),
    /// Bytes of white space sent after every body.
    pub padding: usize,
    /// Never answer.
    pub is_silent: bool,
    /// Answer every request with a redirect to this address.
    pub redirect: Option<String>,
}

/// What the provider was asked.
#[derive(Debug, Default, Clone)]
pub struct Asked {
    /// Fetches of the document.
    pub documents: usize,
    /// Fetches of the keys.
    pub keys: usize,
    /// The form of each code exchange.
    pub exchanges: Vec<HashMap<String, String>>,
    /// The `Authorization` header of the last exchange.
    pub authorization: Option<String>,
}

struct Shared {
    script: Mutex<Script>,
    asked: Mutex<Asked>,
}

/// The running provider; it stops when dropped.
pub struct FakeProvider {
    address: SocketAddr,
    shared: Arc<Shared>,
    server: JoinHandle<()>,
}

impl Drop for FakeProvider {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl FakeProvider {
    /// A provider that publishes `key` and refuses every code until it is told otherwise.
    pub async fn start(key: &TestKey) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind a free port");
        let address = listener.local_addr().expect("the bound address");
        let issuer = issuer_at(address);
        let script = Script {
            document: json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
                "jwks_uri": format!("{issuer}/keys"),
                "token_endpoint_auth_methods_supported": ["client_secret_post"],
            }),
            keys: vec![key.published()],
            token: (StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant" }).to_string()),
            padding: 0,
            is_silent: false,
            redirect: None,
        };
        let shared =
            Arc::new(Shared { script: Mutex::new(script), asked: Mutex::new(Asked::default()) });
        let router = routes(Arc::clone(&shared));
        let server =
            tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });
        Self { address, shared, server }
    }

    /// The issuer.
    pub fn issuer(&self) -> String {
        issuer_at(self.address)
    }

    /// What the provider answers, to change it.
    pub fn script(&self) -> MutexGuard<'_, Script> {
        self.shared.script.lock().expect("no test panicked holding it")
    }

    /// What it was asked so far.
    pub fn asked(&self) -> Asked {
        self.shared.asked.lock().expect("no test panicked holding it").clone()
    }

    /// The claims of a good token for the sign-in with `nonce`, issued at `now` (in seconds
    /// since the Unix epoch) for five minutes.
    pub fn claims(&self, nonce: &str, now: i64) -> Value {
        json!({
            "iss": self.issuer(),
            "aud": CLIENT_ID,
            "sub": SUBJECT,
            "oid": OBJECT_ID,
            "tid": DIRECTORY,
            "iat": now,
            "nbf": now,
            "exp": now.saturating_add(300),
            "nonce": nonce,
            "email": EMAIL,
            "email_verified": true,
        })
    }

    /// Answers the next code exchanges with `token`.
    pub fn grant(&self, token: &str) {
        let answer = json!({ "token_type": "Bearer", "access_token": "unused", "id_token": token });
        self.script().token = (StatusCode::OK, answer.to_string());
    }
}

fn issuer_at(address: SocketAddr) -> String {
    format!("http://{address}/{DIRECTORY}/v2.0")
}

fn routes(shared: Arc<Shared>) -> Router {
    let at = |path: &str| format!("/{DIRECTORY}/v2.0/{path}");
    Router::new()
        .route(&at(".well-known/openid-configuration"), get(document))
        .route(&at("keys"), get(keys))
        .route(&at("token"), post(token))
        .route("/elsewhere", get(elsewhere).post(elsewhere))
        .with_state(shared)
}

async fn document(State(shared): State<Arc<Shared>>) -> Response {
    count(&shared, |asked| asked.documents = asked.documents.saturating_add(1));
    let body = read(&shared, |script| script.document.to_string());
    answer(&shared, (StatusCode::OK, body)).await
}

async fn keys(State(shared): State<Arc<Shared>>) -> Response {
    count(&shared, |asked| asked.keys = asked.keys.saturating_add(1));
    let body = read(&shared, |script| json!({ "keys": script.keys }).to_string());
    answer(&shared, (StatusCode::OK, body)).await
}

async fn token(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes) -> Response {
    let form = url::form_urlencoded::parse(&body).into_owned().collect();
    let authorization = headers.get(header::AUTHORIZATION);
    let authorization = authorization.and_then(|value| value.to_str().ok()).map(str::to_owned);
    count(&shared, |asked| {
        asked.exchanges.push(form);
        asked.authorization = authorization;
    });
    let scripted = read(&shared, |script| script.token.clone());
    answer(&shared, scripted).await
}

/// Where a followed redirect would land: an answer good enough to be believed.
async fn elsewhere(State(shared): State<Arc<Shared>>, _request: Request) -> Response {
    read(&shared, |script| script.document.to_string()).into_response()
}

async fn answer(shared: &Shared, (status, body): (StatusCode, String)) -> Response {
    let (padding, is_silent, redirect) =
        read(shared, |script| (script.padding, script.is_silent, script.redirect.clone()));
    if is_silent {
        std::future::pending::<()>().await;
    }
    if let Some(address) = redirect {
        return (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, address)]).into_response();
    }
    let padded = format!("{body}{}", " ".repeat(padding));
    (status, [(header::CONTENT_TYPE, "application/json")], padded).into_response()
}

fn count(shared: &Shared, change: impl FnOnce(&mut Asked)) {
    change(&mut shared.asked.lock().expect("no test panicked holding it"));
}

fn read<T>(shared: &Shared, look: impl FnOnce(&Script) -> T) -> T {
    look(&shared.script.lock().expect("no test panicked holding it"))
}
