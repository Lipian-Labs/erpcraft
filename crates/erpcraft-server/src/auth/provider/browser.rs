// SPDX-License-Identifier: AGPL-3.0-only
//! What the callback answers the browser with: a redirect to the client, which listens on the
//! person's own machine, or a small page when there is no client to send it to. The page repeats
//! nothing the request carried, both forbid the browser to load or run anything, and neither
//! lets the callback's address (with the provider's code in it) out as a referrer.

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use erpcraft_api::{LOOPBACK_PATH, ProviderSignInError};

use crate::respond::Enveloped;

/// Nothing may be loaded, run, framed or submitted.
const CONTENT_SECURITY_POLICY: &str =
    "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The page's type.
const HTML: &str = "text/html; charset=utf-8";

/// The page for a sign-in this server does not know (any more).
const EXPIRED_PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Sign in again</title>
</head>
<body>
<h1>Sign in again</h1>
<p>This sign-in has expired or was already used. Close this page, go back to ERPCraft and start again.</p>
</body>
</html>
"#;

/// The page for a server that can't look the sign-in up.
const UNAVAILABLE_PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Try again in a moment</title>
</head>
<body>
<h1>Try again in a moment</h1>
<p>The server can't finish the sign-in right now. Close this page, go back to ERPCraft and start again in a moment.</p>
</body>
</html>
"#;

/// A page for the person, when the browser can't be sent back to the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    /// The sign-in is unknown, spent or expired.
    Expired,
    /// The sign-in can't be looked up now.
    Unavailable,
}

impl Page {
    /// The page as a response.
    pub(super) fn response(self) -> Response {
        let (status, body) = match self {
            Self::Expired => (StatusCode::BAD_REQUEST, EXPIRED_PAGE),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE_PAGE),
        };
        let mut response = (status, body).into_response();
        response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(HTML));
        // Already what the browser should get: the edge layer must not make JSON of it.
        response.extensions_mut().insert(Enveloped);
        protect(response.headers_mut());
        response
    }
}

/// The client that waits for the browser: its port on the person's machine, and the state it
/// made, by which it knows the answer is to its own question.
#[derive(Clone, Copy)]
pub(super) struct WaitingClient<'a> {
    /// The port.
    pub(super) port: u16,
    /// The client's state: 43 characters of base64url, checked when the sign-in started.
    pub(super) state: &'a str,
}

impl WaitingClient<'_> {
    /// Sends the browser to the client with the one-time code, or with the word for what went
    /// wrong.
    pub(super) fn redirect(&self, outcome: Result<&str, ProviderSignInError>) -> Response {
        // Nothing here needs escaping in a query: the state and the code are base64url with
        // underscores, and the words are letters and underscores.
        let answer = match outcome {
            Ok(code) => format!("code={code}"),
            Err(error) => format!("error={}", word(&error)),
        };
        let Self { port, state } = self;
        let address = format!("http://127.0.0.1:{port}{LOOPBACK_PATH}?state={state}&{answer}");
        let Ok(address) = HeaderValue::try_from(address) else {
            tracing::error!("a sign-in's loopback address is not a header value");
            return Page::Unavailable.response();
        };
        let mut response = StatusCode::SEE_OTHER.into_response();
        response.headers_mut().insert(header::LOCATION, address);
        protect(response.headers_mut());
        response
    }
}

/// The word of `error` in the loopback address, as `ProviderSignInError` is written.
fn word(error: &ProviderSignInError) -> &'static str {
    match error {
        ProviderSignInError::Refused => "refused",
        ProviderSignInError::NotLinked => "not_linked",
        ProviderSignInError::Expired => "expired",
        ProviderSignInError::Unavailable => "unavailable",
    }
}

/// Adds the headers both answers carry; the edge layer adds those of every response.
fn protect(headers: &mut HeaderMap) {
    let policy = HeaderValue::from_static(CONTENT_SECURITY_POLICY);
    headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderName;

    use super::*;

    const STATE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

    fn header_of(response: &Response, name: HeaderName) -> &str {
        response.headers().get(name).unwrap().to_str().unwrap()
    }

    #[test]
    fn the_browser_goes_to_this_machine_with_the_clients_state_and_a_code_or_a_word() {
        let client = WaitingClient { port: 49_152, state: STATE };
        let start = format!("http://127.0.0.1:49152/signed-in?state={STATE}");
        for (outcome, answer) in [
            (Ok("abc_DEF-123"), "code=abc_DEF-123"),
            (Err(ProviderSignInError::Refused), "error=refused"),
            (Err(ProviderSignInError::NotLinked), "error=not_linked"),
            (Err(ProviderSignInError::Expired), "error=expired"),
            (Err(ProviderSignInError::Unavailable), "error=unavailable"),
        ] {
            let response = client.redirect(outcome);
            assert_eq!(response.status(), StatusCode::SEE_OTHER);
            assert_eq!(header_of(&response, header::LOCATION), format!("{start}&{answer}"));
            assert_eq!(header_of(&response, header::REFERRER_POLICY), "no-referrer");
        }
    }

    #[test]
    fn the_words_are_those_the_client_reads() {
        for error in [
            ProviderSignInError::Refused,
            ProviderSignInError::NotLinked,
            ProviderSignInError::Expired,
            ProviderSignInError::Unavailable,
        ] {
            let text = serde_json::Value::from(word(&error));
            let read: ProviderSignInError = serde_json::from_value(text).unwrap();
            assert_eq!(word(&read), word(&error));
        }
    }

    #[test]
    fn a_page_is_html_that_may_load_nothing() {
        for (page, status) in [(Page::Expired, 400), (Page::Unavailable, 503)] {
            let response = page.response();
            assert_eq!(response.status().as_u16(), status);
            assert_eq!(header_of(&response, header::CONTENT_TYPE), HTML);
            let policy = header_of(&response, header::CONTENT_SECURITY_POLICY);
            assert!(policy.starts_with("default-src 'none'"), "{policy}");
            assert_eq!(header_of(&response, header::REFERRER_POLICY), "no-referrer");
            assert!(response.extensions().get::<Enveloped>().is_some());
        }
    }
}
