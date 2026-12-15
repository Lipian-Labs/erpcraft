// SPDX-License-Identifier: AGPL-3.0-only
//! [`ProviderDocument`]: what a provider publishes about itself (OpenID Connect Discovery 1.0),
//! checked, and the address it gives to send a browser to.

use serde::Deserialize;
use url::Url;

use crate::address::endpoint_url;
use crate::crypto::code_challenge;
use crate::error::{OidcError, Resource, TokenRefusal};

/// What is asked of the provider: an id token, with the person's email and name.
const SCOPES: &str = "openid email profile";

/// The client secret sent by HTTP Basic.
const SECRET_BASIC: &str = "client_secret_basic";
/// The client secret sent in the request's body.
const SECRET_POST: &str = "client_secret_post";

/// How the provider takes the client secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientAuthentication {
    /// In the `Authorization` header.
    Basic,
    /// In the body.
    Body,
}

/// The document as published; whatever else it says is not read.
#[derive(Deserialize)]
struct Published {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
}

/// A provider's published document, its addresses checked.
#[derive(Debug, Clone)]
pub struct ProviderDocument {
    issuer: String,
    authorization: Url,
    pub(crate) token: Url,
    pub(crate) keys: Url,
    pub(crate) authentication: ClientAuthentication,
    answers_name_issuer: bool,
}

/// What one sign-in sends the browser to the provider with. It holds secrets, so it has no
/// `Debug`.
pub struct AuthorizationRequest<'a> {
    /// The application's id at the provider.
    pub client_id: &'a str,
    /// Where the provider sends the browser back; registered at the provider.
    pub redirect_uri: &'a str,
    /// Comes back with the answer, and finds this sign-in again.
    pub state: &'a str,
    /// Comes back inside the id token, and ties it to this sign-in.
    pub nonce: &'a str,
    /// Kept by the server until the code is exchanged; only its challenge is sent.
    pub code_verifier: &'a str,
}

impl ProviderDocument {
    /// The document in `body`, published by the provider configured as `issuer` (and the same
    /// as a URL).
    pub(crate) fn read(body: &[u8], (issuer, url): (&str, &Url)) -> Result<Self, OidcError> {
        let published: Published = serde_json::from_slice(body)
            .map_err(|source| OidcError::NotUnderstood { resource: Resource::Document, source })?;
        if published.issuer != issuer {
            return Err(OidcError::OtherIssuer);
        }
        let address = |text: &str, name: &'static str| {
            endpoint_url(text, url).ok_or(OidcError::InsecureAddress(name))
        };
        let methods = published.token_endpoint_auth_methods_supported;
        Ok(Self {
            authorization: address(&published.authorization_endpoint, "authorization_endpoint")?,
            token: address(&published.token_endpoint, "token_endpoint")?,
            keys: address(&published.jwks_uri, "jwks_uri")?,
            authentication: client_authentication(methods.as_deref())?,
            answers_name_issuer: published.authorization_response_iss_parameter_supported,
            issuer: published.issuer,
        })
    }

    /// The address to open in the browser: the authorization code flow, with the PKCE challenge
    /// by the `S256` method.
    pub fn authorization_url(&self, request: &AuthorizationRequest<'_>) -> String {
        let mut url = self.authorization.clone();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", request.client_id)
            .append_pair("redirect_uri", request.redirect_uri)
            .append_pair("scope", SCOPES)
            .append_pair("state", request.state)
            .append_pair("nonce", request.nonce)
            .append_pair("code_challenge", &code_challenge(request.code_verifier))
            .append_pair("code_challenge_method", "S256");
        url.into()
    }

    /// Checks the `iss` the provider put in its answer to the browser (RFC 9207): the issuer's
    /// own when there is one, and there must be one when the document promises it.
    ///
    /// # Errors
    /// [`TokenRefusal::WrongIssuer`] or [`TokenRefusal::MissingClaim`].
    pub fn check_answer_issuer(&self, iss: Option<&str>) -> Result<(), TokenRefusal> {
        match iss {
            Some(iss) if iss == self.issuer => Ok(()),
            Some(_) => Err(TokenRefusal::WrongIssuer),
            None if self.answers_name_issuer => Err(TokenRefusal::MissingClaim("iss")),
            None => Ok(()),
        }
    }
}

/// The first way of `methods` this crate knows: a provider lists the one it prefers first.
/// Without a list it is HTTP Basic (Discovery 1.0, section 3).
fn client_authentication(methods: Option<&[String]>) -> Result<ClientAuthentication, OidcError> {
    let Some(methods) = methods else {
        return Ok(ClientAuthentication::Basic);
    };
    methods
        .iter()
        .find_map(|method| match method.as_str() {
            SECRET_BASIC => Some(ClientAuthentication::Basic),
            SECRET_POST => Some(ClientAuthentication::Body),
            _ => None,
        })
        .ok_or(OidcError::NoClientAuthentication)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::{Value, json};

    use super::*;

    const ISSUER: &str = "https://id.example.com/acme";

    fn published() -> Value {
        json!({
            "issuer": ISSUER,
            "authorization_endpoint": "https://id.example.com/acme/authorize?policy=staff",
            "token_endpoint": "https://id.example.com/acme/token",
            "jwks_uri": "https://keys.example.com/acme",
        })
    }

    fn read(document: &Value) -> Result<ProviderDocument, OidcError> {
        let url = Url::parse(ISSUER).unwrap();
        ProviderDocument::read(&serde_json::to_vec(document).unwrap(), (ISSUER, &url))
    }

    /// `published()` with `name` set to `value`.
    fn with(name: &str, value: Value) -> Value {
        let mut document = published();
        document[name] = value;
        document
    }

    #[test]
    fn the_browser_is_sent_with_the_whole_request_and_only_the_challenge() {
        let url = read(&published()).unwrap().authorization_url(&AuthorizationRequest {
            client_id: "app 1",
            redirect_uri: "https://erp.example.com/back",
            state: "the-state",
            nonce: "the-nonce",
            code_verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        });
        assert!(!url.contains("dBjftJeZ4CVP"), "{url}");
        let parsed = Url::parse(&url).unwrap();
        let pairs: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        for (name, value) in [
            ("policy", "staff"),
            ("response_type", "code"),
            ("client_id", "app 1"),
            ("redirect_uri", "https://erp.example.com/back"),
            ("scope", "openid email profile"),
            ("state", "the-state"),
            ("nonce", "the-nonce"),
            ("code_challenge", "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"),
            ("code_challenge_method", "S256"),
        ] {
            assert_eq!(pairs.get(name).map(String::as_str), Some(value), "{name}");
        }
        assert_eq!(pairs.len(), 9);
    }

    #[test]
    fn another_issuer_is_refused_even_by_one_character() {
        for issuer in ["https://id.example.com/acme/", "https://ID.example.com/acme", "https://x"] {
            let outcome = read(&with("issuer", json!(issuer)));
            assert!(matches!(outcome, Err(OidcError::OtherIssuer)), "{issuer}");
        }
    }

    #[test]
    fn every_address_must_be_https() {
        for name in ["authorization_endpoint", "token_endpoint", "jwks_uri"] {
            for address in ["http://id.example.com/x", "http://127.0.0.1/x", "x", "file:///x"] {
                let outcome = read(&with(name, json!(address)));
                let named = matches!(outcome, Err(OidcError::InsecureAddress(at)) if at == name);
                assert!(named, "{name} {address}");
            }
        }
    }

    #[test]
    fn a_document_without_an_address_is_not_understood() {
        let mut document = published();
        document.as_object_mut().unwrap().remove("jwks_uri");
        assert!(matches!(read(&document), Err(OidcError::NotUnderstood { .. })));
    }

    #[test]
    fn the_secret_goes_the_first_way_the_provider_lists() {
        let method = |methods: Value| {
            read(&with("token_endpoint_auth_methods_supported", methods))
                .map(|document| document.authentication)
        };
        let basic = ClientAuthentication::Basic;
        assert_eq!(read(&published()).unwrap().authentication, basic);
        assert_eq!(method(json!(["private_key_jwt", SECRET_BASIC, SECRET_POST])).unwrap(), basic);
        let body = ClientAuthentication::Body;
        assert_eq!(method(json!([SECRET_POST, "private_key_jwt", SECRET_BASIC])).unwrap(), body);
        let neither = method(json!(["private_key_jwt"]));
        assert!(matches!(neither, Err(OidcError::NoClientAuthentication)));
    }

    #[test]
    fn an_answer_names_this_issuer_or_none_unless_one_was_promised() {
        let document = read(&published()).unwrap();
        assert_eq!(document.check_answer_issuer(None), Ok(()));
        assert_eq!(document.check_answer_issuer(Some(ISSUER)), Ok(()));
        let other = document.check_answer_issuer(Some("https://evil.example.com"));
        assert_eq!(other, Err(TokenRefusal::WrongIssuer));
        let promised = with("authorization_response_iss_parameter_supported", json!(true));
        let missing = read(&promised).unwrap().check_answer_issuer(None);
        assert_eq!(missing, Err(TokenRefusal::MissingClaim("iss")));
    }
}
