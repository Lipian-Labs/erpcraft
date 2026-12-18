// SPDX-License-Identifier: AGPL-3.0-only
//! What the tests reach and sign in with, read when they are built, and the helpers they share.
//!
//! | Variable | What it is |
//! |---|---|
//! | `ERPCRAFT_BROWSER_SERVER` | The server's base URL (`http://127.0.0.1:8080`), on another origin than the page |
//! | `ERPCRAFT_BROWSER_FIXTURE` | The fixture's base URL (`http://127.0.0.1:8091`) |
//! | `ERPCRAFT_BROWSER_TENANT` | The tenant `erpcraft-admin tenant create` made |
//! | `ERPCRAFT_BROWSER_EMAIL` | Its user's email |
//! | `ERPCRAFT_BROWSER_PASSWORD` | The user's password, made in the CI step and never committed |
//!
//! A test whose variable was not set when it was built fails, naming it.

use erpcraft_api::{Record, SessionResponse, SignInRequest};
use erpcraft_client::{Client, IdempotencyKey, RetryPolicy};
use serde_json::json;

/// The value variable `$name` had when the tests were built.
macro_rules! setting {
    ($name:literal) => {
        match option_env!($name) {
            Some(value) => value,
            None => panic!(concat!(
                $name,
                " was not set when the browser tests were built (crates/erpcraft-client/README.md)"
            )),
        }
    };
}

/// A country every tenant has (erpcraft-admin's tenants get the ISO countries).
const COUNTRY: &str = "United States of America (the)";
/// A currency every tenant has.
const CURRENCY: &str = "USD";
/// How many characters of a random key make a name unique enough for one run: with the letter
/// before it, the longest abbreviation a company takes (10 characters).
const SUFFIX_LENGTH: usize = 9;

/// The server's base URL.
pub fn server() -> &'static str {
    setting!("ERPCRAFT_BROWSER_SERVER")
}

/// The fixture's base URL.
pub fn fixture() -> &'static str {
    setting!("ERPCRAFT_BROWSER_FIXTURE")
}

/// The tenant's name.
pub fn tenant() -> &'static str {
    setting!("ERPCRAFT_BROWSER_TENANT")
}

/// The sign-in request of the test user.
pub fn sign_in_request() -> SignInRequest {
    SignInRequest {
        tenant: tenant().to_owned(),
        email: setting!("ERPCRAFT_BROWSER_EMAIL").to_owned(),
        password: setting!("ERPCRAFT_BROWSER_PASSWORD").to_owned(),
        code: None,
    }
}

/// A client of the server that never retries, so a test sees each answer as it came.
pub fn server_client() -> Client {
    Client::new(server()).unwrap().with_retry_policy(RetryPolicy::NONE)
}

/// A client of the server signed in as the test user, and the session it got.
pub async fn signed_in() -> (Client, SessionResponse) {
    let client = server_client();
    let session = client.sign_in(sign_in_request()).await.unwrap();
    (client, session)
}

/// A client of the fixture signing with a made-up key: the fixture checks no token, and a
/// signed call makes the browser send the same preflight the server gets.
pub fn fixture_client() -> Client {
    Client::new(fixture()).unwrap().with_api_key(tenant(), "browser-test-made-up-key")
}

/// Text no other run has used, for names that must be unique in the tenant.
pub fn unique() -> String {
    let key = IdempotencyKey::random().unwrap();
    key.as_str()[..SUFFIX_LENGTH].to_owned()
}

/// A new company's body, named and abbreviated by `suffix`.
pub fn company(suffix: &str) -> Record {
    let body = json!({
        "company_name": format!("Browser test {suffix}"),
        "abbr": format!("B{suffix}"),
        "country": COUNTRY,
        "default_currency": CURRENCY,
    });
    body.as_object().unwrap().clone()
}

/// The browser's wall clock in whole milliseconds, for a lower bound on a wait.
pub fn now_millis() -> u64 {
    // Whole milliseconds since 1970 fit an f64 exactly; the cast drops no part of a millisecond
    // the tests need.
    js_sys::Date::now() as u64
}
