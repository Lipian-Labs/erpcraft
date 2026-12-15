// SPDX-License-Identifier: AGPL-3.0-only
//! Asking the provider: what is sent, what is remembered and for how long, keys that change, and
//! a provider that is down, slow, too talkative or not the one configured.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use erpcraft_oidc::{
    ClientSecret, HttpLimits, Identity, OidcClient, OidcError, OidcErrorKind, Provider, Redemption,
    Resource, SubjectSource, TokenRefusal, UnixTime,
};
use serde_json::json;

use common::keys::TestKey;
use common::{CLIENT_ID, FakeProvider, SUBJECT};

const NOW: i64 = 1_800_000_000;
const NONCE: &str = "nonce-of-this-sign-in";
const SECRET: &str = "s3cret: with+odd~characters";

/// Signs in at `provider` with `client` at `now`.
async fn redeem_at(
    client: &OidcClient,
    provider: &FakeProvider,
    now: i64,
) -> Result<Identity, OidcError> {
    let settings = Provider {
        issuer: provider.issuer(),
        client_id: CLIENT_ID.to_owned(),
        subject: SubjectSource::Sub,
    };
    let redemption = Redemption {
        code: "the-code",
        redirect_uri: "https://erp.example.com/back",
        code_verifier: "the-verifier",
        nonce: NONCE,
        client_secret: &ClientSecret::new(SECRET.to_owned()),
    };
    client.redeem(&settings, &redemption, UnixTime::from_secs(now)).await
}

/// A provider that grants a good token signed by `key` at any time of these tests.
async fn granting(key: &TestKey) -> FakeProvider {
    let provider = FakeProvider::start(key).await;
    provider.grant(&long_lived(key, &provider));
    provider
}

/// A token good for a day from [`NOW`].
fn long_lived(key: &TestKey, provider: &FakeProvider) -> String {
    let mut claims = provider.claims(NONCE, NOW);
    claims["exp"] = json!(NOW + 86_400);
    key.token(&claims)
}

fn client() -> OidcClient {
    OidcClient::new().expect("a client")
}

/// A client that soon gives up and reads little.
fn impatient_client() -> OidcClient {
    OidcClient::with_limits(HttpLimits {
        timeout: Duration::from_millis(200),
        max_answer_bytes: 4_096,
        ..HttpLimits::default()
    })
    .expect("a client")
}

#[tokio::test]
async fn the_exchange_sends_the_code_the_verifier_and_the_secret_in_the_body() {
    let provider = granting(&TestKey::es256("key-1")).await;
    redeem_at(&client(), &provider, NOW).await.unwrap();
    let asked = provider.asked();
    let form = asked.exchanges.first().unwrap();
    for (name, value) in [
        ("grant_type", "authorization_code"),
        ("code", "the-code"),
        ("redirect_uri", "https://erp.example.com/back"),
        ("code_verifier", "the-verifier"),
        ("client_id", CLIENT_ID),
        ("client_secret", SECRET),
    ] {
        assert_eq!(form.get(name).map(String::as_str), Some(value), "{name}");
    }
    assert_eq!(asked.authorization, None);
}

#[tokio::test]
async fn a_provider_that_prefers_basic_gets_the_secret_in_the_header_only() {
    let provider = granting(&TestKey::es256("key-1")).await;
    provider.script().document["token_endpoint_auth_methods_supported"] =
        json!(["client_secret_basic", "client_secret_post"]);
    redeem_at(&client(), &provider, NOW).await.unwrap();
    let asked = provider.asked();
    assert!(asked.authorization.is_some_and(|value| value.starts_with("Basic ")));
    let form = asked.exchanges.first().unwrap();
    assert!(!form.contains_key("client_secret") && !form.contains_key("client_id"), "{form:?}");
}

#[tokio::test]
async fn the_document_and_the_keys_are_kept_for_an_hour() {
    let provider = granting(&TestKey::es256("key-1")).await;
    let client = client();
    for now in [NOW, NOW + 1, NOW + 3_599] {
        redeem_at(&client, &provider, now).await.unwrap();
    }
    assert_eq!((provider.asked().documents, provider.asked().keys), (1, 1));
    redeem_at(&client, &provider, NOW + 3_600).await.unwrap();
    assert_eq!((provider.asked().documents, provider.asked().keys), (2, 2));
}

#[tokio::test]
async fn many_sign_ins_at_once_make_one_fetch() {
    let provider = Arc::new(granting(&TestKey::es256("key-1")).await);
    let client = Arc::new(client());
    let mut sign_ins = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let (client, provider) = (Arc::clone(&client), Arc::clone(&provider));
        sign_ins.spawn(async move { redeem_at(&client, &provider, NOW).await });
    }
    while let Some(outcome) = sign_ins.join_next().await {
        assert_eq!(outcome.unwrap().unwrap().subject, SUBJECT);
    }
    assert_eq!((provider.asked().documents, provider.asked().keys), (1, 1));
}

#[tokio::test]
async fn a_new_key_is_fetched_but_not_more_than_once_a_minute() {
    let provider = granting(&TestKey::es256("key-1")).await;
    let client = client();
    redeem_at(&client, &provider, NOW).await.unwrap();
    let rotated = TestKey::es256("key-2");
    provider.script().keys = vec![rotated.published()];
    provider.grant(&long_lived(&rotated, &provider));
    let early = redeem_at(&client, &provider, NOW + 59).await;
    assert!(matches!(early, Err(OidcError::Token(TokenRefusal::UnknownKey))), "{early:?}");
    assert_eq!(provider.asked().keys, 1);
    redeem_at(&client, &provider, NOW + 60).await.unwrap();
    assert_eq!(provider.asked().keys, 2);
    // Made-up tokens: ten in the next minute ask for nothing.
    provider.grant(&long_lived(&TestKey::es256("made-up"), &provider));
    for _ in 0..10 {
        let refused = redeem_at(&client, &provider, NOW + 90).await;
        assert!(matches!(refused, Err(OidcError::Token(TokenRefusal::UnknownKey))));
    }
    assert_eq!(provider.asked().keys, 2);
}

#[tokio::test]
async fn a_provider_that_is_down_is_unreachable_and_left_alone_for_a_moment() {
    let provider = granting(&TestKey::es256("key-1")).await;
    let good = provider.script().document.clone();
    provider.script().document = json!("being repaired");
    let client = client();
    let first = redeem_at(&client, &provider, NOW).await.unwrap_err();
    assert!(matches!(first, OidcError::NotUnderstood { resource: Resource::Document, .. }));
    let again = redeem_at(&client, &provider, NOW + 5).await.unwrap_err();
    assert!(matches!(again, OidcError::Paused(Resource::Document)), "{again:?}");
    assert_eq!(provider.asked().documents, 1);
    provider.script().document = good;
    assert!(redeem_at(&client, &provider, NOW + 10).await.is_ok());
}

#[tokio::test]
async fn nobody_listening_is_unreachable() {
    // A port that was free a moment ago, and that nothing listens on now.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let issuer = format!("http://{address}");
    let outcome = client().discover(&issuer, UnixTime::from_secs(NOW)).await;
    let error = outcome.map(|_| ()).unwrap_err();
    assert!(matches!(error, OidcError::Unreachable { resource: Resource::Document, .. }));
    assert_eq!(error.kind(), OidcErrorKind::Unreachable);
}

#[tokio::test]
async fn an_answer_that_never_comes_is_given_up() {
    let provider = granting(&TestKey::es256("key-1")).await;
    provider.script().is_silent = true;
    let error = redeem_at(&impatient_client(), &provider, NOW).await.unwrap_err();
    assert!(matches!(error, OidcError::Unreachable { .. }), "{error:?}");
}

#[tokio::test]
async fn an_answer_that_is_too_large_is_not_read_to_its_end() {
    let provider = granting(&TestKey::es256("key-1")).await;
    provider.script().padding = 1_000_000;
    let error = redeem_at(&impatient_client(), &provider, NOW).await.unwrap_err();
    assert!(matches!(error, OidcError::TooLarge(Resource::Document)), "{error:?}");
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let provider = granting(&TestKey::es256("key-1")).await;
    provider.script().redirect = Some("/elsewhere".to_owned());
    let error = redeem_at(&client(), &provider, NOW).await.unwrap_err();
    let expected = matches!(error, OidcError::Status { resource: Resource::Document, status: 307 });
    assert!(expected, "{error:?}");
}

#[tokio::test]
async fn a_document_of_another_issuer_is_refused() {
    let provider = granting(&TestKey::es256("key-1")).await;
    provider.script().document["issuer"] = json!("https://id.example.com");
    let error = redeem_at(&client(), &provider, NOW).await.unwrap_err();
    assert!(matches!(error, OidcError::OtherIssuer), "{error:?}");
}

#[tokio::test]
async fn an_issuer_must_be_https_or_on_this_machine() {
    for issuer in ["http://id.example.com", "id.example.com", "", "https://id.example.com/#a"] {
        let outcome = client().discover(issuer, UnixTime::from_secs(NOW)).await;
        assert!(matches!(outcome, Err(OidcError::InvalidIssuer)), "{issuer}");
    }
}

#[tokio::test]
async fn the_token_endpoints_refusals_are_told_apart_and_their_text_goes_nowhere() {
    let provider = granting(&TestKey::es256("key-1")).await;
    let client = client();
    for (status, code, kind) in [
        (StatusCode::BAD_REQUEST, "invalid_grant", OidcErrorKind::Refused),
        (StatusCode::UNAUTHORIZED, "invalid_client", OidcErrorKind::Misconfigured),
        (StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", OidcErrorKind::Unreachable),
        (StatusCode::OK, "no token here", OidcErrorKind::Misconfigured),
    ] {
        let body = json!({ "error": code, "error_description": "for ana: the-code" });
        provider.script().token = (status, body.to_string());
        let error = redeem_at(&client, &provider, NOW).await.unwrap_err();
        assert_eq!(error.kind(), kind, "{error:?}");
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("the-code") && !shown.contains("s3cret"), "{shown}");
    }
}

#[tokio::test]
async fn a_second_client_in_the_process_works_like_the_first() {
    let provider = granting(&TestKey::es256("key-1")).await;
    let (first, second) = (client(), client());
    assert!(redeem_at(&first, &provider, NOW).await.is_ok());
    assert!(redeem_at(&second, &provider, NOW).await.is_ok());
}
