// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through a provider, against a real Postgres and a made-up provider on loopback:
//! the whole flow from the client's start to a session, and every way its parts can be wrong,
//! missing, spent or out of reach. Who may sign in is in `provider_accounts.rs`. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/provider_setup.rs"]
mod provider_setup;

use axum::http::{Method, StatusCode, header};
use erpcraft_api::PROVIDER_CALLBACK_PATH;
use erpcraft_server::{Config, SignInConfig};
use serde_json::{Value, json};

use common::{Fixture, TENANT, TENANT_NAME, User, request};
use provider_setup::fake::keys::TestKey;
use provider_setup::fake::{CLIENT_ID, EMAIL, FakeProvider, OBJECT_ID};
use provider_setup::{
    Client, LABEL, PUBLIC_URL, Page, SECRET_NAME, SECRET_TEXT, Stage, add_provider, remove_provider,
};

const USD: &str = "/api/v1/currencies/USD";

/// A stage whose person has a user, linked already.
async fn linked_stage() -> (Stage, User) {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    stage.link(&user, OBJECT_ID).await;
    (stage, user)
}

/// Checks `page` is the plain page for a sign-in the server does not know, repeating none of
/// `secrets`.
fn assert_expired(page: &Page, secrets: &[&str]) {
    assert_eq!(page.status, StatusCode::BAD_REQUEST, "{page:?}");
    assert_eq!(page.headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    let policy = page.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(policy.contains("default-src 'none'"), "{policy}");
    assert_eq!(page.headers[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(page.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
    assert!(page.body.contains("start again"), "{page:?}");
    for secret in secrets {
        assert!(!page.body.contains(secret), "{page:?}");
    }
}

#[tokio::test]
async fn the_whole_flow_ends_in_a_session_that_opens_the_api() {
    let (stage, user) = linked_stage().await;
    let methods = stage.methods(TENANT_NAME).await;
    let provider = json!({ "kind": "browser", "label": LABEL });
    assert_eq!(methods.body["data"], json!({ "password": true, "provider": provider }));

    let client = Client::new('a');
    let asked = stage.at_provider(TENANT_NAME, &client).await;
    let redirect_uri = format!("{PUBLIC_URL}{PROVIDER_CALLBACK_PATH}");
    assert_eq!(asked["client_id"], CLIENT_ID);
    assert_eq!(asked["redirect_uri"], redirect_uri);
    assert_eq!(asked["response_type"], "code");
    assert_ne!(asked["state"], client.state, "the client's state is not shown to the provider");

    let page = stage.return_with(&asked, &stage.claims(&asked)).await;
    assert_eq!(page.headers[header::REFERRER_POLICY], "no-referrer");
    assert!(page.body.is_empty(), "{page:?}");
    let code = client.code(&page);
    let exchanged = stage.provider.asked().exchanges;
    let form = exchanged.first().unwrap();
    assert_eq!(form["code"], "the-providers-code");
    assert_eq!(form["client_secret"], SECRET_TEXT);
    assert_eq!(form["redirect_uri"], redirect_uri);

    let session = stage.exchange(TENANT_NAME, &client, &code).await;
    assert_eq!(session.status, StatusCode::OK, "{session:?}");
    let access = session.body["data"]["access_token"].as_str().unwrap();
    let signed_in = User { api_key: access.to_owned(), ..user };
    let usd = stage.fixture.call(&signed_in, (Method::GET, USD), None).await;
    assert_eq!(usd.status, StatusCode::OK, "{usd:?}");
    stage.finish().await;
}

#[tokio::test]
async fn a_token_that_is_wrong_in_one_way_is_refused() {
    let (stage, _) = linked_stage().await;
    for (name, value) in [
        ("iss", json!("https://id.example.com")),
        ("aud", json!("another-application")),
        ("nonce", json!("another-nonce")),
        ("exp", json!(1_000_000_000)),
        ("tid", json!("00000000-0000-0000-0000-000000000000")),
    ] {
        let client = Client::new('a');
        let page = stage.sign_in(&client, |claims| claims[name] = value).await;
        assert_eq!(client.error(&page), "refused", "{name}");
    }
    let client = Client::new('a');
    let asked = stage.at_provider(TENANT_NAME, &client).await;
    let forged = TestKey::es256("key-1").token(&stage.claims(&asked));
    stage.provider.grant(&forged);
    let page = stage.callback(&[("state", asked["state"].as_str()), ("code", "c")]).await;
    assert_eq!(client.error(&page), "refused", "a signature by another key");
    stage.finish().await;
}

#[tokio::test]
async fn a_state_works_once() {
    let (stage, _) = linked_stage().await;
    let client = Client::new('a');
    let asked = stage.at_provider(TENANT_NAME, &client).await;
    let claims = stage.claims(&asked);
    client.code(&stage.return_with(&asked, &claims).await);
    let again = stage.return_with(&asked, &claims).await;
    assert_expired(&again, &[&asked["state"], "the-providers-code", &client.state]);
    assert_eq!(stage.provider.asked().exchanges.len(), 1, "a spent state asks nobody");
    stage.finish().await;
}

#[tokio::test]
async fn a_callback_without_a_known_state_is_a_page() {
    let stage = Stage::new().await;
    let script = "<script>alert(1)</script>";
    for query in [
        vec![],
        vec![("code", "c")],
        vec![("state", "made-up"), ("code", "c")],
        vec![("state", script), ("error", script), ("error_description", script)],
        vec![("state", "nul\0nul"), ("code", "c")],
        vec![("state", "a"), ("state", "b")],
    ] {
        assert_expired(&stage.callback(&query).await, &["script", "made-up"]);
    }
    stage.finish().await;
}

#[tokio::test]
async fn a_head_request_does_not_spend_the_state() {
    let (stage, _) = linked_stage().await;
    let client = Client::new('a');
    let asked = stage.at_provider(TENANT_NAME, &client).await;
    let target = format!("{PROVIDER_CALLBACK_PATH}?state={}&code=c", asked["state"]);
    let head = stage.browse(Method::HEAD, &target).await;
    assert_eq!(head.status, StatusCode::METHOD_NOT_ALLOWED, "{head:?}");
    client.code(&stage.return_with(&asked, &stage.claims(&asked)).await);
    stage.finish().await;
}

#[tokio::test]
async fn a_code_works_once_and_only_with_its_own_verifier() {
    let (stage, _) = linked_stage().await;
    let client = Client::new('a');
    let code = client.code(&stage.sign_in(&client, |_| {}).await);
    let first = stage.exchange(TENANT_NAME, &client, &code).await;
    assert_eq!(first.status, StatusCode::OK, "{first:?}");
    let second = stage.exchange(TENANT_NAME, &client, &code).await;
    assert_eq!(second.status, StatusCode::UNAUTHORIZED, "{second:?}");
    assert_eq!(second.code(), Some("UNAUTHENTICATED"));

    let code = client.code(&stage.sign_in(&client, |_| {}).await);
    let thief = Client::new('b');
    let stolen = stage.exchange(TENANT_NAME, &thief, &code).await;
    assert_eq!(stolen.status, StatusCode::UNAUTHORIZED, "{stolen:?}");
    let unknown = stage.exchange("No such tenant", &client, &code).await;
    assert_eq!(unknown.body["error"], stolen.body["error"], "refused alike");
    stage.finish().await;
}

#[tokio::test]
async fn a_providers_error_is_one_word_and_its_text_goes_nowhere() {
    let (stage, _) = linked_stage().await;
    for (error, word) in [
        ("access_denied", "refused"),
        ("something_else", "refused"),
        ("temporarily_unavailable", "unavailable"),
    ] {
        let client = Client::new('a');
        let asked = stage.at_provider(TENANT_NAME, &client).await;
        let query =
            [("state", asked["state"].as_str()), ("error", error), ("error_description", "ana")];
        let page = stage.callback(&query).await;
        assert_eq!(client.received(&page).len(), 1, "the state and the word only");
        assert_eq!(client.error(&page), word, "{error}");
    }
    assert!(stage.provider.asked().exchanges.is_empty());
    stage.finish().await;
}

#[tokio::test]
async fn an_answer_from_another_issuer_is_refused_before_its_code_is_used() {
    let (stage, _) = linked_stage().await;
    let client = Client::new('a');
    let asked = stage.at_provider(TENANT_NAME, &client).await;
    stage.provider.grant(&stage.key.token(&stage.claims(&asked)));
    let state = asked["state"].as_str();
    let query = [("state", state), ("code", "c"), ("iss", "https://evil.example.com")];
    assert_eq!(client.error(&stage.callback(&query).await), "refused");
    assert!(stage.provider.asked().exchanges.is_empty());

    let asked = stage.at_provider(TENANT_NAME, &client).await;
    stage.provider.grant(&stage.key.token(&stage.claims(&asked)));
    let issuer = stage.provider.issuer();
    let query = [("state", asked["state"].as_str()), ("code", "c"), ("iss", issuer.as_str())];
    client.code(&stage.callback(&query).await);
    stage.finish().await;
}

#[tokio::test]
async fn a_provider_that_fails_midway_is_unavailable_to_the_client() {
    let (stage, _) = linked_stage().await;
    let client = Client::new('a');
    let asked = stage.at_provider(TENANT_NAME, &client).await;
    stage.provider.script().token = (StatusCode::BAD_GATEWAY, String::new());
    let page = stage.callback(&[("state", asked["state"].as_str()), ("code", "c")]).await;
    assert_eq!(client.error(&page), "unavailable");
    stage.finish().await;
}

#[tokio::test]
async fn a_provider_that_is_down_is_said_at_the_start() {
    let fixture_stage = Stage::new().await;
    let down = FakeProvider::start(&TestKey::es256("key-1")).await;
    let issuer = down.issuer();
    drop(down);
    let owner = &fixture_stage.fixture.db.pool;
    remove_provider(owner, TENANT).await;
    add_provider(owner, TENANT, &issuer).await;
    let reply = fixture_stage.start(TENANT_NAME, &Client::new('a')).await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "{reply:?}");
    let message = reply.body["error"]["message"].as_str().unwrap();
    assert!(message.contains("can't be reached"), "{message}");
    assert!(!message.contains("127.0.0.1"), "{message}");
    fixture_stage.finish().await;
}

#[tokio::test]
async fn a_server_that_is_not_set_up_for_the_tenants_provider_says_so() {
    let secrets = tempfile::tempdir().unwrap();
    let (url, folder) = (Some(PUBLIC_URL.to_owned()), Some(secrets.path().to_path_buf()));
    for sign_in in [
        SignInConfig::default(),
        SignInConfig { public_url: None, secrets_dir: folder.clone() },
        SignInConfig { public_url: url.clone(), secrets_dir: None },
        // Everything set, but no file for the secret.
        SignInConfig { public_url: url, secrets_dir: folder },
    ] {
        let fixture = Fixture::with_config(Config { sign_in, ..Config::default() }).await;
        let key = TestKey::es256("key-1");
        let provider = FakeProvider::start(&key).await;
        add_provider(&fixture.db.pool, TENANT, &provider.issuer()).await;
        let stage = Stage { fixture, provider, key, secrets: tempfile::tempdir().unwrap() };
        let reply = stage.start(TENANT_NAME, &Client::new('a')).await;
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "{reply:?}");
        let message = reply.body["error"]["message"].as_str().unwrap();
        assert!(message.contains("administrator") && !message.contains(SECRET_NAME), "{message}");
        assert_eq!(stage.provider.asked().documents, 0);
        stage.finish().await;
    }
}

#[tokio::test]
async fn a_changed_secret_is_used_without_a_restart() {
    let (stage, _) = linked_stage().await;
    let client = Client::new('a');
    client.code(&stage.sign_in(&client, |_| {}).await);
    std::fs::write(stage.secrets.path().join(SECRET_NAME), "a-newer-secret").unwrap();
    client.code(&stage.sign_in(&client, |_| {}).await);
    let sent: Vec<String> =
        stage.provider.asked().exchanges.iter().map(|form| form["client_secret"].clone()).collect();
    assert_eq!(sent, [SECRET_TEXT, "a-newer-secret"]);
    stage.finish().await;
}

#[tokio::test]
async fn a_tenant_without_a_provider_is_as_before_and_reads_like_an_unknown_one() {
    let fixture = Fixture::new().await;
    let user = fixture.user(EMAIL, &[]).await;
    let post = async |path: &str, body: Value| {
        fixture.send(request(None, (Method::POST, path), (Some(&body), None))).await
    };
    let mut refusals = Vec::new();
    for tenant in [TENANT_NAME, "No such tenant"] {
        let methods = post("/api/v1/auth/methods", json!({ "tenant": tenant })).await;
        assert_eq!(methods.status, StatusCode::OK, "{methods:?}");
        assert_eq!(methods.body["data"], json!({ "password": true, "provider": null }));
        let client = Client::new('a');
        let start = json!({
            "tenant": tenant,
            "port": client.port,
            "state": client.state,
            "code_challenge": erpcraft_api::code_challenge(&client.verifier),
        });
        let refused = post("/api/v1/auth/provider/start", start).await;
        assert_eq!(refused.status, StatusCode::NOT_FOUND, "{refused:?}");
        refusals.push(refused.body["error"].clone());
    }
    assert_eq!(refusals[0], refusals[1]);
    let password =
        json!({ "tenant": TENANT_NAME, "email": user.email, "password": common::PASSWORD });
    let session = post("/api/v1/auth/sign-in", password).await;
    assert_eq!(session.status, StatusCode::OK, "{session:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_start_that_could_not_come_back_is_a_bad_request() {
    let stage = Stage::new().await;
    let good = Client::new('a');
    for client in [
        Client { port: 0, ..Client::new('a') },
        Client { state: "short".to_owned(), ..Client::new('a') },
        Client { state: format!("{}&", &good.state[..42]), ..Client::new('a') },
    ] {
        let reply = stage.start(TENANT_NAME, &client).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{reply:?}");
    }
    stage.finish().await;
}
