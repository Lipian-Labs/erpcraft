// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through a tenant's OpenID Connect provider (#102): which ways a tenant signs in,
//! starting a sign-in at the provider, and exchanging the one-time code for a session.
//!
//! The listener the browser comes back to is not here: a desktop program listens on
//! 127.0.0.1, a browser client is sent back by a redirect, and this crate builds for both. What
//! both need is here: [`ProviderSecrets`], the code verifier and the state one sign-in is made
//! with, from the system's random bytes (the Web Crypto API in a browser).

use std::fmt;

use erpcraft_api::{
    CLIENT_SECRET_BYTES, FinishProviderSignIn, PROVIDER_FINISH_PATH, PROVIDER_START_PATH,
    ProviderSignInStarted, SIGN_IN_METHODS_PATH, SessionResponse, SignInMethods,
    SignInMethodsRequest, StartProviderSignIn, client_secret, code_challenge,
};
use reqwest::Method;

use crate::client::{Client, to_json};
use crate::credentials::Credentials;
use crate::error::ClientError;
use crate::wire::{Signature, decode};

/// The code verifier and the state of one sign-in through a provider: 32 random bytes each, as
/// 43 characters of base64url. Neither is ever shown: the `Debug` names the type and nothing in
/// it, and the verifier leaves only in the body of [`Client::finish_provider_sign_in`]. Make a
/// new one for every sign-in; the state is compared with [`ProviderSecrets::is_state`].
pub struct ProviderSecrets {
    verifier: String,
    state: String,
}

impl ProviderSecrets {
    /// A fresh verifier and state from the system's random source.
    ///
    /// # Errors
    /// [`ClientError::Random`] when the system gives no random bytes.
    pub fn random() -> Result<Self, ClientError> {
        Ok(Self { verifier: random_secret()?, state: random_secret()? })
    }

    /// The state, as the client sends it to start the sign-in and the browser brings it back.
    pub fn state(&self) -> &str {
        &self.state
    }

    /// Whether `candidate` is this sign-in's state. Every byte is compared, with no early
    /// exit, so the time taken does not tell how much of a guess was right; a length that
    /// differs (the state's is public: 43) is refused at once.
    pub fn is_state(&self, candidate: &str) -> bool {
        let expected = self.state.as_bytes();
        let candidate = candidate.as_bytes();
        if expected.len() != candidate.len() {
            return false;
        }
        let difference =
            expected.iter().zip(candidate).fold(0_u8, |seen, (left, right)| seen | (left ^ right));
        difference == 0
    }

    /// The `S256` challenge of the verifier, sent to start the sign-in.
    pub fn code_challenge(&self) -> String {
        code_challenge(&self.verifier)
    }
}

impl fmt::Debug for ProviderSecrets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ProviderSecrets").finish_non_exhaustive()
    }
}

/// 32 bytes from the system's random source, as a client secret.
fn random_secret() -> Result<String, ClientError> {
    let mut bytes = [0_u8; CLIENT_SECRET_BYTES];
    getrandom::fill(&mut bytes).map_err(ClientError::Random)?;
    Ok(client_secret(&bytes))
}

impl Client {
    /// Which ways `tenant` signs in (`POST /api/v1/auth/methods`): whether everybody may use a
    /// password, and the tenant's provider if it has one. A tenant that does not exist is
    /// answered as one with a password and no provider. Changes nothing here.
    ///
    /// # Errors
    /// The errors of any call.
    pub async fn sign_in_methods(&self, tenant: &str) -> Result<SignInMethods, ClientError> {
        let body = to_json(&SignInMethodsRequest { tenant: tenant.to_owned() })?;
        let call = self.call(Method::POST, SIGN_IN_METHODS_PATH, (Signature::Anonymous, body));
        Ok(decode(self.exchange(call).await?)?.data)
    }

    /// Starts a sign-in through `tenant`'s provider (`POST /api/v1/auth/provider/start`), with
    /// the browser to come back to `port` of 127.0.0.1 carrying `secrets`' state. Gives the page
    /// to open in the system browser. Changes nothing here.
    ///
    /// # Errors
    /// [`ClientError::Api`] when the server refuses (a tenant with no provider, a malformed
    /// body), and the other errors of any call.
    pub async fn start_provider_sign_in(
        &self,
        tenant: &str,
        port: u16,
        secrets: &ProviderSecrets,
    ) -> Result<ProviderSignInStarted, ClientError> {
        let request = StartProviderSignIn {
            tenant: tenant.to_owned(),
            port,
            state: secrets.state.clone(),
            code_challenge: secrets.code_challenge(),
        };
        let body = to_json(&request)?;
        let call = self.call(Method::POST, PROVIDER_START_PATH, (Signature::Anonymous, body));
        Ok(decode(self.exchange(call).await?)?.data)
    }

    /// Ends a sign-in through `tenant`'s provider (`POST /api/v1/auth/provider/finish`):
    /// exchanges the one-time `code` the browser brought back, with `secrets`' verifier, for a
    /// session, and keeps it as [`Client::sign_in`] does (a new generation and lineage, so a
    /// [`crate::BoundClient`] of the session before is no longer current).
    ///
    /// # Errors
    /// [`ClientError::Api`] when the server refuses the code (used, expired, another verifier),
    /// and the other errors of any call; the credentials are then unchanged.
    pub async fn finish_provider_sign_in(
        &self,
        tenant: &str,
        code: &str,
        secrets: &ProviderSecrets,
    ) -> Result<SessionResponse, ClientError> {
        let request = FinishProviderSignIn {
            tenant: tenant.to_owned(),
            code: code.to_owned(),
            code_verifier: secrets.verifier.clone(),
        };
        let body = to_json(&request)?;
        let call = self.call(Method::POST, PROVIDER_FINISH_PATH, (Signature::Anonymous, body));
        let session: SessionResponse = decode(self.exchange(call).await?)?.data;
        let credentials =
            Credentials::Session { tenant: tenant.to_owned(), session: session.clone() };
        self.session_state().with(|store| store.set(credentials));
        Ok(session)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use erpcraft_api::{ErrorCode, is_client_state, is_code_challenge, is_code_verifier};
    use serde_json::{Value, json};

    use super::*;
    use crate::loopback::{Canned, envelope, listener_and_client, serve};

    /// A session as the server sends it.
    fn session_data() -> Value {
        json!({
            "access_token": "secret-access-2",
            "access_expires_at": "2026-12-15T10:00:00Z",
            "refresh_token": "secret-refresh-2",
            "refresh_expires_at": "2026-12-22T10:00:00Z",
        })
    }

    /// A refusal with `code`, as the server sends it.
    fn refusal(status: &'static str, code: &str) -> Canned {
        let meta = json!({"request_id": "r9", "cursor": null, "has_more": null});
        let error = json!({"code": code, "message": "Refused.", "details": []});
        let body = json!({"data": null, "error": error, "meta": meta}).to_string();
        Canned::Answer { status, headers: String::new(), body }
    }

    fn sent_json(body: &str) -> Value {
        serde_json::from_str(body).unwrap()
    }

    #[test]
    fn secrets_have_the_shape_the_server_checks_and_differ() {
        let first = ProviderSecrets::random().unwrap();
        let second = ProviderSecrets::random().unwrap();
        assert!(is_client_state(first.state()) && is_code_verifier(&first.verifier));
        assert!(is_code_challenge(&first.code_challenge()));
        assert_ne!(first.state(), second.state());
        assert_ne!(first.verifier, second.verifier);
        assert_ne!(first.state, first.verifier);
    }

    #[test]
    fn only_the_very_state_matches() {
        let secrets = ProviderSecrets::random().unwrap();
        let state = secrets.state().to_owned();
        assert!(secrets.is_state(&state));
        let mut changed = state.clone().into_bytes();
        if let Some(last) = changed.last_mut() {
            *last = if *last == b'A' { b'B' } else { b'A' };
        }
        let changed = String::from_utf8(changed).unwrap();
        let longer = format!("{state}A");
        let other = ProviderSecrets::random().unwrap();
        for refused in ["", changed.as_str(), longer.as_str(), &state[1..], other.state()] {
            assert!(!secrets.is_state(refused), "{refused:?}");
        }
    }

    #[test]
    fn the_debug_of_secrets_shows_none() {
        let secrets = ProviderSecrets::random().unwrap();
        let shown = format!("{secrets:?}");
        assert!(!shown.contains(secrets.state()) && !shown.contains(&secrets.verifier), "{shown}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_methods_of_a_tenant_are_asked_without_credentials() {
        let (listener, client) = listener_and_client();
        let methods = json!({"password": false, "provider": {"label": "Contoso"}});
        let server = serve(listener, vec![Canned::ok("", envelope(&methods))]);
        let answer = client.sign_in_methods("acme").await.unwrap();
        assert!(!answer.password);
        assert_eq!(answer.provider.map(|provider| provider.label).as_deref(), Some("Contoso"));
        let sent = server.join().unwrap();
        assert!(sent[0].head.starts_with("post /api/v1/auth/methods "), "{}", sent[0].head);
        assert!(!sent[0].head.contains("authorization") && !sent[0].head.contains("x-tenant"));
        assert_eq!(sent_json(&sent[0].body), json!({"tenant": "acme"}));
        assert!(!client.is_signed_in());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_refused_methods_call_is_the_servers_refusal() {
        let (listener, client) = listener_and_client();
        let server = serve(listener, vec![refusal("429 Too Many Requests", "RATE_LIMITED")]);
        let error = client.sign_in_methods("acme").await.unwrap_err();
        assert_eq!(error.code(), Some(ErrorCode::RateLimited));
        server.join().unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn starting_sends_the_port_the_state_and_the_challenge_of_the_verifier() {
        let (listener, client) = listener_and_client();
        let started = json!({
            "authorization_url": "https://login.example/authorize?x=1",
            "expires_at": "2026-12-15T10:05:00Z",
        });
        let server = serve(listener, vec![Canned::ok("", envelope(&started))]);
        // The verifier and its challenge of RFC 7636, appendix B.
        let secrets = ProviderSecrets {
            verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned(),
            state: "A".repeat(43),
        };
        let answer = client.start_provider_sign_in("acme", 49152, &secrets).await.unwrap();
        assert_eq!(answer.authorization_url, "https://login.example/authorize?x=1");
        let sent = server.join().unwrap();
        assert!(sent[0].head.starts_with("post /api/v1/auth/provider/start "));
        assert!(!sent[0].head.contains("authorization:"));
        let expected = json!({
            "tenant": "acme",
            "port": 49152,
            "state": secrets.state(),
            "code_challenge": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
        });
        assert_eq!(sent_json(&sent[0].body), expected);
        assert!(!sent[0].body.contains(&secrets.verifier), "the verifier stays here until finish");
        assert!(!client.is_signed_in());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_refused_start_is_the_servers_refusal() {
        let (listener, client) = listener_and_client();
        let server = serve(listener, vec![refusal("400 Bad Request", "BAD_REQUEST")]);
        let secrets = ProviderSecrets::random().unwrap();
        let error = client.start_provider_sign_in("acme", 49152, &secrets).await.unwrap_err();
        assert_eq!(error.code(), Some(ErrorCode::BadRequest));
        server.join().unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn finishing_keeps_the_session_in_a_new_generation() {
        let (listener, client) = listener_and_client();
        let server = serve(listener, vec![Canned::ok("", envelope(&session_data()))]);
        let earlier = Credentials::Session {
            tenant: "acme".to_owned(),
            session: crate::credentials::tests::session("1"),
        };
        client.session_state().with(|store| store.set(earlier));
        let bound_before = client.bound().unwrap();
        let before = client.session_state().with(|store| store.stamp());
        let secrets = ProviderSecrets::random().unwrap();
        let session = client.finish_provider_sign_in("acme", "one-time", &secrets).await.unwrap();
        assert_eq!(session.access_token, "secret-access-2");
        let after = client.session_state().with(|store| store.stamp());
        assert_ne!(after.generation, before.generation);
        assert_ne!(after.lineage, before.lineage);
        assert!(!bound_before.is_current(), "a client bound to the session before is replaced");
        let held = client.session_state().with(|store| {
            let tenant = store.credentials().bearer().map(|bearer| bearer.tenant);
            (tenant, store.credentials().session().map(|s| s.access_token.clone()))
        });
        assert_eq!(held, (Some("acme".to_owned()), Some("secret-access-2".to_owned())));
        let sent = server.join().unwrap();
        assert!(sent[0].head.starts_with("post /api/v1/auth/provider/finish "));
        let expected =
            json!({"tenant": "acme", "code": "one-time", "code_verifier": secrets.verifier});
        assert_eq!(sent_json(&sent[0].body), expected);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_refused_finish_leaves_the_credentials_as_they_were() {
        let (listener, client) = listener_and_client();
        let server = serve(listener, vec![refusal("401 Unauthorized", "UNAUTHENTICATED")]);
        let before = client.session_state().with(|store| store.stamp());
        let secrets = ProviderSecrets::random().unwrap();
        let error = client.finish_provider_sign_in("acme", "used", &secrets).await.unwrap_err();
        assert_eq!(error.code(), Some(ErrorCode::Unauthenticated));
        assert_eq!(client.session_state().with(|store| store.stamp()), before);
        assert!(!client.is_signed_in());
        server.join().unwrap();
    }
}
