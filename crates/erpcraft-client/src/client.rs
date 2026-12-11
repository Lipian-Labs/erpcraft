// SPDX-License-Identifier: AGPL-3.0-only
//! [`Client`]: one server, its credentials, and the sign-in routes. The record routes are in
//! `records` and the typed layer in `typed`; both go through [`Client::exchange`].

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use erpcraft_api::{RefreshRequest, SessionResponse, SignInRequest};
use reqwest::{Method, Url};
use serde::Serialize;

use crate::credentials::Credentials;
use crate::error::ClientError;
use crate::key::new_key;
use crate::path::auth_path;
use crate::retry::RetryPolicy;
use crate::transport::Transport;
use crate::wire::{Answer, Call, Signature, decode, decode_empty, is_write, prepare};

/// How long one try of a call may take by default (native targets).
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// A client of one ERPCraft server. Clones share the connection pool and the credentials, so
/// signing in, refreshing or signing out through one clone is seen by all.
#[derive(Debug, Clone)]
pub struct Client {
    /// The base URL without a trailing `/` (`https://erp.example`).
    base: Arc<str>,
    /// How calls are sent.
    transport: Transport,
    /// What calls are signed with.
    credentials: Arc<Mutex<Credentials>>,
}

impl Client {
    /// A client of the server at `base_url` (`https://erp.example`, or a prefix such as
    /// `https://example.org/erp`), not signed in, retrying as [`RetryPolicy::default`].
    ///
    /// # Errors
    /// [`ClientError::InvalidBaseUrl`] for anything but an absolute `http` or `https` URL without
    /// a query or fragment; [`ClientError::Transport`] if the HTTP client cannot be built (no TLS).
    pub fn new(base_url: &str) -> Result<Self, ClientError> {
        let invalid = || ClientError::InvalidBaseUrl(base_url.to_owned());
        let url = Url::parse(base_url).map_err(|_| invalid())?;
        let plain = url.query().is_none() && url.fragment().is_none();
        if !matches!(url.scheme(), "http" | "https") || !plain || url.cannot_be_a_base() {
            return Err(invalid());
        }
        let http = reqwest::Client::builder().build().map_err(ClientError::Transport)?;
        let policy = RetryPolicy::default();
        let transport = Transport { http, policy, timeout: DEFAULT_TIMEOUT };
        Ok(Self {
            base: Arc::from(base_url.trim_end_matches('/')),
            transport,
            credentials: Arc::new(Mutex::new(Credentials::None)),
        })
    }

    /// The same client signing every call with the API key `key` of tenant `tenant` (its name).
    #[must_use]
    pub fn with_api_key(self, tenant: &str, key: &str) -> Self {
        let credentials = Credentials::ApiKey { tenant: tenant.to_owned(), key: key.to_owned() };
        self.set_credentials(credentials);
        self
    }

    /// The same client retrying as `policy` ([`RetryPolicy::NONE`] never retries).
    #[must_use]
    pub fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.transport.policy = policy;
        self
    }

    /// The same client giving each try of a call `timeout` (native targets; in a browser a try
    /// lasts as long as `fetch` allows).
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.transport.timeout = timeout;
        self
    }

    /// Whether the client has credentials (a session or an API key).
    pub fn is_signed_in(&self) -> bool {
        self.credentials().bearer().is_some()
    }

    /// Signs in (`POST /api/v1/auth/sign-in`) and keeps the session's tokens and tenant for the
    /// calls that follow. Returns the session, whose expiry times say when to [`Client::refresh`].
    ///
    /// # Errors
    /// [`ClientError::Api`] with `UNAUTHENTICATED` for a wrong email, password or tenant, and
    /// the other errors of any call.
    pub async fn sign_in(&self, request: SignInRequest) -> Result<SessionResponse, ClientError> {
        let body = to_json(&request)?;
        let call = self.call(Method::POST, &auth_path("sign-in"), (Signature::Anonymous, body));
        let session: SessionResponse = decode(self.exchange(call).await?)?.data;
        self.keep_session(request.tenant, &session);
        Ok(session)
    }

    /// Exchanges the session's refresh token for a new pair (`POST /api/v1/auth/refresh`) and
    /// keeps it.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without a session (an API key has none to refresh);
    /// [`ClientError::Api`] with `UNAUTHENTICATED` when the refresh token was used or expired.
    pub async fn refresh(&self) -> Result<SessionResponse, ClientError> {
        let (tenant, refresh_token) =
            self.credentials().refresh().ok_or(ClientError::NotSignedIn)?;
        let body = to_json(&RefreshRequest { refresh_token })?;
        let signature = Signature::Tenant(tenant.clone());
        let call = self.call(Method::POST, &auth_path("refresh"), (signature, body));
        let session: SessionResponse = decode(self.exchange(call).await?)?.data;
        self.keep_session(tenant, &session);
        Ok(session)
    }

    /// Ends the session on the server (`POST /api/v1/auth/sign-out`) and forgets the
    /// credentials. With an API key, only forgets it: a key is revoked where it was made.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without credentials; the errors of any call. The
    /// credentials are forgotten whatever the server answers.
    pub async fn sign_out(&self) -> Result<(), ClientError> {
        let credentials = std::mem::take(&mut *self.lock());
        let bearer = credentials.bearer().ok_or(ClientError::NotSignedIn)?;
        if matches!(credentials, Credentials::ApiKey { .. }) {
            return Ok(());
        }
        let call =
            self.call(Method::POST, &auth_path("sign-out"), (Signature::Bearer(bearer), None));
        decode_empty(self.exchange(call).await?).map(|_| ())
    }

    /// A call to `path` of this server.
    pub(crate) fn call(
        &self,
        method: Method,
        path: &str,
        (signature, body): (Signature, Option<Vec<u8>>),
    ) -> Call {
        Call { method, url: format!("{}{path}", self.base), signature, body }
    }

    /// The bearer signature of a record call.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without credentials.
    pub(crate) fn signed(&self) -> Result<Signature, ClientError> {
        self.credentials().bearer().map(Signature::Bearer).ok_or(ClientError::NotSignedIn)
    }

    /// Sends `call` with its retries; a write gets one idempotency key, made here, for all of
    /// them.
    ///
    /// # Errors
    /// [`ClientError::Random`] without random bytes for the key; [`ClientError::Transport`].
    pub(crate) async fn exchange(&self, call: Call) -> Result<Answer, ClientError> {
        let key = if is_write(&call.method) { Some(new_key()?) } else { None };
        self.transport.send(&prepare(call, key)).await
    }

    fn keep_session(&self, tenant: String, session: &SessionResponse) {
        self.set_credentials(Credentials::Session {
            tenant,
            access_token: session.access_token.clone(),
            refresh_token: session.refresh_token.clone(),
        });
    }

    fn credentials(&self) -> Credentials {
        self.lock().clone()
    }

    fn set_credentials(&self, credentials: Credentials) {
        *self.lock() = credentials;
    }

    /// The credentials, even after a panic elsewhere while they were held: they are replaced
    /// whole, never left half written.
    fn lock(&self) -> std::sync::MutexGuard<'_, Credentials> {
        self.credentials.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `value` as a JSON body.
///
/// # Errors
/// [`ClientError::Convert`] if it cannot be written as JSON.
pub(crate) fn to_json<T: Serialize>(value: &T) -> Result<Option<Vec<u8>>, ClientError> {
    serde_json::to_vec(value).map(Some).map_err(ClientError::Convert)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_absolute_http_urls_are_accepted() {
        for url in ["erp.example", "ftp://erp.example", "https://e.example/?a=1", "mailto:a@b"] {
            assert!(matches!(Client::new(url), Err(ClientError::InvalidBaseUrl(_))), "{url}");
        }
        let client = Client::new("https://erp.example/prefix/").unwrap();
        let call = client.call(Method::GET, "/api/v1/companies", (Signature::Anonymous, None));
        assert_eq!(call.url, "https://erp.example/prefix/api/v1/companies");
        assert!(!client.is_signed_in());
    }

    #[test]
    fn an_api_key_signs_record_calls_with_its_tenant() {
        let client = Client::new("https://erp.example").unwrap().with_api_key("acme", "key-1");
        let Ok(Signature::Bearer(bearer)) = client.signed() else { panic!("not signed") };
        assert_eq!((bearer.tenant.as_str(), bearer.token.as_str()), ("acme", "key-1"));
        let anonymous = Client::new("https://erp.example").unwrap();
        assert!(matches!(anonymous.signed(), Err(ClientError::NotSignedIn)));
    }

    #[test]
    fn a_session_is_kept_with_the_tenant_named_at_sign_in() {
        let client = Client::new("https://erp.example").unwrap();
        let session = SessionResponse {
            access_token: "a1".to_owned(),
            access_expires_at: "2026-12-11T10:00:00Z".to_owned(),
            refresh_token: "r1".to_owned(),
            refresh_expires_at: "2026-12-18T10:00:00Z".to_owned(),
        };
        client.clone().keep_session("acme".to_owned(), &session);
        assert_eq!(client.credentials().refresh(), Some(("acme".to_owned(), "r1".to_owned())));
        assert!(client.is_signed_in());
    }
}
