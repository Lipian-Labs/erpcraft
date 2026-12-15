// SPDX-License-Identifier: AGPL-3.0-only
//! The id token, through the whole exchange with a made-up provider: each allowed algorithm
//! signs in, and each check fails on its own, with every other part of the token good.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_oidc::{
    ClientSecret, Identity, OidcClient, OidcError, Provider, Redemption, SubjectSource,
    TokenRefusal, UnixTime,
};
use serde_json::{Value, json};

use common::keys::{TestKey, encoded, hmac_token};
use common::{CLIENT_ID, DIRECTORY, EMAIL, FakeProvider, OBJECT_ID, SUBJECT};

const NOW: i64 = 1_800_000_000;
const NONCE: &str = "nonce-of-this-sign-in";

/// A provider publishing one key, and a client.
struct Stage {
    key: TestKey,
    provider: FakeProvider,
    client: OidcClient,
}

impl Stage {
    async fn with_key(key: TestKey) -> Self {
        let provider = FakeProvider::start(&key).await;
        Self { key, provider, client: OidcClient::new().expect("a client") }
    }

    async fn new() -> Self {
        Self::with_key(TestKey::es256("key-1")).await
    }

    fn good_claims(&self) -> Value {
        self.provider.claims(NONCE, NOW)
    }

    /// What signing in with `token` gives, the person's id read from `subject`.
    async fn redeem_as(&self, subject: SubjectSource, token: &str) -> Result<Identity, OidcError> {
        self.provider.grant(token);
        let provider =
            Provider { issuer: self.provider.issuer(), client_id: CLIENT_ID.to_owned(), subject };
        let redemption = Redemption {
            code: "the-code",
            redirect_uri: "https://erp.example.com/back",
            code_verifier: "the-verifier",
            nonce: NONCE,
            client_secret: &ClientSecret::new("the-secret".to_owned()),
        };
        self.client.redeem(&provider, &redemption, UnixTime::from_secs(NOW)).await
    }

    /// Why signing in with `token` is refused; `None` if it is not.
    async fn refusal(&self, token: &str) -> Option<TokenRefusal> {
        match self.redeem_as(SubjectSource::Sub, token).await {
            Ok(_) => None,
            Err(OidcError::Token(refusal)) => Some(refusal),
            Err(other) => panic!("not a refused token: {other:?}"),
        }
    }

    /// Why good claims with `name` set to `value` are refused.
    async fn refusal_with(&self, name: &str, value: Value) -> Option<TokenRefusal> {
        let mut claims = self.good_claims();
        claims[name] = value;
        self.refusal(&self.key.token(&claims)).await
    }
}

#[tokio::test]
async fn every_allowed_algorithm_signs_in() {
    for key in [
        TestKey::rs256("key-1"),
        TestKey::ps256("key-1"),
        TestKey::es256("key-1"),
        TestKey::es384("key-1"),
    ] {
        let stage = Stage::with_key(key).await;
        let token = stage.key.token(&stage.good_claims());
        let identity = stage.redeem_as(SubjectSource::Sub, &token).await.unwrap();
        assert_eq!(identity.issuer, stage.provider.issuer());
        assert_eq!(identity.subject, SUBJECT);
        assert_eq!(identity.verified_email.as_deref(), Some(EMAIL));
    }
}

#[tokio::test]
async fn with_object_ids_the_subject_is_the_object_id_in_the_issuers_directory() {
    let stage = Stage::new().await;
    let mut claims = stage.good_claims();
    claims.as_object_mut().unwrap().remove("email_verified");
    let unsaid = stage.redeem_as(SubjectSource::Oid, &stage.key.token(&claims)).await.unwrap();
    assert_eq!((unsaid.subject.as_str(), unsaid.verified_email), (OBJECT_ID, None));
    claims["xms_edov"] = json!(true);
    let identity = stage.redeem_as(SubjectSource::Oid, &stage.key.token(&claims)).await.unwrap();
    assert_eq!(identity.verified_email.as_deref(), Some(EMAIL));
    claims["tid"] = json!(DIRECTORY.replace('8', "9"));
    let outcome = stage.redeem_as(SubjectSource::Oid, &stage.key.token(&claims)).await;
    assert!(matches!(outcome, Err(OidcError::Token(TokenRefusal::WrongDirectory))));
}

#[tokio::test]
async fn each_claim_is_checked_on_its_own() {
    let stage = Stage::new().await;
    let other_issuer = format!("{}/", stage.provider.issuer());
    for (name, value, refusal) in [
        ("iss", json!(other_issuer), TokenRefusal::WrongIssuer),
        ("iss", json!([stage.provider.issuer()]), TokenRefusal::Malformed),
        ("aud", json!("another-application"), TokenRefusal::WrongAudience),
        ("aud", json!([CLIENT_ID, "another"]), TokenRefusal::WrongParty),
        ("azp", json!("another-application"), TokenRefusal::WrongParty),
        ("exp", json!(NOW - 61), TokenRefusal::Expired),
        ("exp", json!("tomorrow"), TokenRefusal::Malformed),
        ("exp", Value::Null, TokenRefusal::MissingClaim("exp")),
        ("nbf", json!(NOW + 61), TokenRefusal::NotYetValid),
        ("iat", json!(NOW + 61), TokenRefusal::IssuedInTheFuture),
        ("nonce", json!("nonce-of-another-sign-in"), TokenRefusal::WrongNonce),
        ("nonce", Value::Null, TokenRefusal::MissingClaim("nonce")),
        ("sub", json!(""), TokenRefusal::BadSubject),
    ] {
        let shown = format!("{name} = {value}");
        assert_eq!(stage.refusal_with(name, value).await, Some(refusal), "{shown}");
    }
    assert_eq!(stage.refusal_with("azp", json!(CLIENT_ID)).await, None);
}

#[tokio::test]
async fn an_email_the_provider_did_not_verify_is_left_out() {
    let stage = Stage::new().await;
    for verified in [json!(false), json!("true"), Value::Null] {
        let mut claims = stage.good_claims();
        claims["email_verified"] = verified;
        let token = stage.key.token(&claims);
        let identity = stage.redeem_as(SubjectSource::Sub, &token).await.unwrap();
        assert_eq!(identity.verified_email, None);
    }
}

#[tokio::test]
async fn a_signature_by_another_key_or_over_other_claims_is_refused() {
    let stage = Stage::new().await;
    let claims = stage.good_claims();
    let forged = TestKey::es256("key-1").token(&claims);
    assert_eq!(stage.refusal(&forged).await, Some(TokenRefusal::BadSignature));
    let token = stage.key.token(&claims);
    let parts: Vec<&str> = token.split('.').collect();
    let mut changed = claims.clone();
    changed["sub"] = json!("somebody-else");
    let swapped = format!("{}.{}.{}", parts[0], encoded(&changed), parts[2]);
    assert_eq!(stage.refusal(&swapped).await, Some(TokenRefusal::BadSignature));
    let unsigned = format!("{}.{}.", parts[0], parts[1]);
    assert_eq!(stage.refusal(&unsigned).await, Some(TokenRefusal::BadSignature));
}

#[tokio::test]
async fn an_rsa_signature_over_other_claims_is_refused() {
    for key in [TestKey::rs256("key-1"), TestKey::ps256("key-1")] {
        let stage = Stage::with_key(key).await;
        let token = stage.key.token(&stage.good_claims());
        let (message, _) = token.rsplit_once('.').unwrap();
        let other = stage.key.token(&json!({ "sub": "x" }));
        let (_, signature) = other.rsplit_once('.').unwrap();
        let refusal = stage.refusal(&format!("{message}.{signature}")).await;
        assert_eq!(refusal, Some(TokenRefusal::BadSignature));
    }
}

#[tokio::test]
async fn no_signature_and_no_hmac_is_ever_taken() {
    let stage = Stage::with_key(TestKey::rs256("key-1")).await;
    let claims = stage.good_claims();
    for algorithm in ["none", "None", "nOnE", ""] {
        let header = json!({ "alg": algorithm, "kid": "key-1" });
        let token = format!("{}.{}.", encoded(&header), encoded(&claims));
        assert_eq!(stage.refusal(&token).await, Some(TokenRefusal::Malformed), "{algorithm:?}");
    }
    // The old confusion: an HMAC whose secret is the public key, which anybody knows.
    let published = stage.key.published();
    let modulus = published["n"].as_str().unwrap().as_bytes().to_vec();
    for secret in [modulus, published.to_string().into_bytes()] {
        let token = hmac_token(("key-1", &secret), &claims);
        assert_eq!(stage.refusal(&token).await, Some(TokenRefusal::AlgorithmNotAllowed));
    }
}

#[tokio::test]
async fn the_header_and_the_key_it_names_must_agree() {
    let stage = Stage::new().await;
    let claims = stage.good_claims();
    let signed_with = |header: Value| stage.key.token_with_header(&header, &claims);
    for (header, refusal) in [
        (json!({ "alg": "RS256", "kid": "key-1" }), TokenRefusal::KeyMismatch),
        (json!({ "alg": "ES384", "kid": "key-1" }), TokenRefusal::KeyMismatch),
        (json!({ "alg": "RS512", "kid": "key-1" }), TokenRefusal::AlgorithmNotAllowed),
        (json!({ "alg": "ES256" }), TokenRefusal::NoKeyId),
        (json!({ "alg": "ES256", "kid": "key-2" }), TokenRefusal::UnknownKey),
        (
            json!({ "alg": "ES256", "kid": "key-1", "crit": ["exp"], "exp": 1 }),
            TokenRefusal::CriticalExtension,
        ),
        (
            json!({ "alg": "ES256", "kid": "key-1", "crit": ["b64"], "b64": true }),
            TokenRefusal::CriticalExtension,
        ),
    ] {
        let token = signed_with(header.clone());
        assert_eq!(stage.refusal(&token).await, Some(refusal), "{header}");
    }
}

#[tokio::test]
async fn a_key_published_for_another_algorithm_is_not_used() {
    let stage = Stage::with_key(TestKey::rs256("key-1")).await;
    stage.provider.script().keys[0]["alg"] = json!("PS256");
    let token = stage.key.token(&stage.good_claims());
    assert_eq!(stage.refusal(&token).await, Some(TokenRefusal::KeyMismatch));
}

#[tokio::test]
async fn a_key_inside_the_token_is_never_believed() {
    let stage = Stage::new().await;
    let forger = TestKey::es256("key-1");
    let header = json!({ "alg": "ES256", "kid": "key-1", "jwk": forger.published() });
    let token = forger.token_with_header(&header, &stage.good_claims());
    assert_eq!(stage.refusal(&token).await, Some(TokenRefusal::BadSignature));
}

#[tokio::test]
async fn what_is_no_token_at_all_is_malformed() {
    let stage = Stage::new().await;
    for text in ["", "a", "a.b", "a.b.c", "a.b.c.d", "....", "é.é.é"] {
        assert_eq!(stage.refusal(text).await, Some(TokenRefusal::Malformed), "{text:?}");
    }
}

#[tokio::test]
async fn a_refusal_repeats_nothing_of_the_token() {
    let stage = Stage::new().await;
    let mut claims = stage.good_claims();
    claims["exp"] = json!("a-private-text");
    let outcome = stage.redeem_as(SubjectSource::Sub, &stage.key.token(&claims)).await;
    let error = outcome.unwrap_err();
    let cause = std::error::Error::source(&error).map(ToString::to_string);
    let shown = format!("{error} {error:?} {cause:?}");
    for secret in ["a-private-text", NONCE, EMAIL, SUBJECT, "the-code", "the-verifier"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}
