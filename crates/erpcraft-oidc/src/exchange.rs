// SPDX-License-Identifier: AGPL-3.0-only
//! The exchange of the provider's code for an id token (RFC 6749, section 4.1.3, with the PKCE
//! verifier of RFC 7636). Of an error answer only its code is read, and only the codes known
//! here; the provider's own text goes nowhere.

use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::{RequestBuilder, StatusCode};
use serde::Deserialize;
use url::form_urlencoded::{Serializer, byte_serialize};

use crate::client::Redemption;
use crate::document::{ClientAuthentication, ProviderDocument};
use crate::error::{OidcError, Resource};
use crate::http::Http;
use crate::secret::IdToken;

const JSON: &str = "application/json";
const FORM: &str = "application/x-www-form-urlencoded";

/// A successful answer; the access token it also holds is not read.
#[derive(Deserialize)]
struct Granted {
    id_token: String,
}

/// An error answer.
#[derive(Deserialize)]
struct Refused {
    error: String,
}

/// Exchanges the code of `redemption` at the token endpoint `document` gives.
pub(crate) async fn exchange(
    http: &Http,
    document: &ProviderDocument,
    (client_id, redemption): (&str, &Redemption<'_>),
) -> Result<IdToken, OidcError> {
    let request = token_request(http, document, (client_id, redemption));
    let (status, body) = http.send(Resource::Token, request).await?;
    if status.is_success() {
        let granted: Granted =
            serde_json::from_slice(&body).map_err(|_secret| OidcError::NoIdToken)?;
        return Ok(IdToken::new(granted.id_token));
    }
    Err(refusal(status, &body))
}

/// The request, with the client secret where the provider takes it. A function of its own: the
/// form's serializer can't be held while the answer is awaited.
fn token_request(
    http: &Http,
    document: &ProviderDocument,
    (client_id, redemption): (&str, &Redemption<'_>),
) -> RequestBuilder {
    let mut form = Serializer::new(String::new());
    form.append_pair("grant_type", "authorization_code")
        .append_pair("code", redemption.code)
        .append_pair("redirect_uri", redemption.redirect_uri)
        .append_pair("code_verifier", redemption.code_verifier);
    let request = http.post(&document.token).header(ACCEPT, JSON).header(CONTENT_TYPE, FORM);
    let secret = redemption.client_secret.expose();
    match document.authentication {
        ClientAuthentication::Basic => {
            let secret = Some(form_encoded(secret));
            request.basic_auth(form_encoded(client_id), secret).body(form.finish())
        }
        ClientAuthentication::Body => {
            form.append_pair("client_id", client_id).append_pair("client_secret", secret);
            request.body(form.finish())
        }
    }
}

/// `text` form-encoded, as both halves of the Basic credentials are (RFC 6749, section 2.3.1).
fn form_encoded(text: &str) -> String {
    byte_serialize(text.as_bytes()).collect()
}

/// What an answer that is not a success means.
fn refusal(status: StatusCode, body: &[u8]) -> OidcError {
    let other = OidcError::Status { resource: Resource::Token, status: status.as_u16() };
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return other;
    }
    let code = serde_json::from_slice::<Refused>(body).map(|refused| refused.error);
    match code.as_deref() {
        Ok("invalid_grant") => OidcError::CodeRefused,
        Ok("invalid_client" | "unauthorized_client") => OidcError::ClientRefused,
        _ if status == StatusCode::UNAUTHORIZED => OidcError::ClientRefused,
        _ => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_told_apart_by_its_code_and_never_repeats_the_text() {
        let text = br#"{"error":"invalid_client","error_description":"secret abc expired"}"#;
        let refused = refusal(StatusCode::UNAUTHORIZED, text);
        assert!(matches!(refused, OidcError::ClientRefused));
        assert!(!format!("{refused} {refused:?}").contains("abc"));
        let spent = refusal(StatusCode::BAD_REQUEST, br#"{"error":"invalid_grant"}"#);
        assert!(matches!(spent, OidcError::CodeRefused));
        let bare = refusal(StatusCode::UNAUTHORIZED, b"");
        assert!(matches!(bare, OidcError::ClientRefused));
        let odd = refusal(StatusCode::BAD_REQUEST, br#"{"error":"invalid_scope"}"#);
        assert!(matches!(odd, OidcError::Status { status: 400, .. }));
        let down = refusal(StatusCode::BAD_GATEWAY, br#"{"error":"invalid_grant"}"#);
        assert!(matches!(down, OidcError::Status { status: 502, .. }));
    }

    #[test]
    fn basic_credentials_are_form_encoded_first() {
        assert_eq!(form_encoded("a:b c+d~é"), "a%3Ab+c%2Bd%7E%C3%A9");
    }
}
