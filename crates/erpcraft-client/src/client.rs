// SPDX-License-Identifier: AGPL-3.0-only
//! [`Client`]: one server, how calls reach it, and the credentials its clones share. The
//! sign-in routes are in `session`, the record routes in `records` and the typed layer in
//! `typed`; all go through [`Client::exchange`] or [`Client::exchange_record`].
//!
//! Tokens and keys must not cross a network in clear, nor follow a redirect elsewhere: the base
//! URL is `https`, or plain `http` only to this machine unless the caller opts in by name
//! ([`Client::new_insecure_http`]); natively, redirects are not followed at all. In a browser
//! `fetch` follows redirects itself, and drops the `Authorization` header when one leads to
//! another origin.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use reqwest::{Method, Url};
use serde::Serialize;

use crate::credentials::{Credentials, Store};
use crate::error::ClientError;
use crate::key::IdempotencyKey;
use crate::links::LinkMemory;
use crate::media::Media;
use crate::retry::RetryPolicy;
use crate::session::SessionState;
use crate::transport::{DEFAULT_MAX_BODY, HELD_BODY_WAIT, Transport};
use crate::wire::{Answer, Call, Signature, is_write, prepare, prepare_as};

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
    /// What calls are signed with, shared by clones.
    session: Arc<SessionState>,
    /// The idempotency key record writes use, when the caller gave one.
    record_key: Option<IdempotencyKey>,
    /// The lineage of the credentials this clone may sign with, for a [`crate::BoundClient`]'s
    /// clone; `None` signs with whatever credentials the store holds.
    binding: Option<u64>,
    /// The link ids of the records the typed layer last read or wrote, shared by clones.
    links: Arc<LinkMemory>,
}

impl Client {
    /// A client of the server at `base_url` (`https://erp.example`, or a prefix such as
    /// `https://example.org/erp`), not signed in, retrying as [`RetryPolicy::default`]. Plain
    /// `http` is taken only to this machine (`localhost`, `127.0.0.1`, `[::1]`).
    ///
    /// # Errors
    /// [`ClientError::InvalidBaseUrl`] for anything but an absolute `http` or `https` URL without
    /// a query or fragment; [`ClientError::InsecureBaseUrl`] for plain `http` to another host;
    /// [`ClientError::Transport`] if the HTTP client cannot be built (no TLS).
    pub fn new(base_url: &str) -> Result<Self, ClientError> {
        Self::build(base_url, false)
    }

    /// As [`Client::new`], but also taking plain `http` to any host. Tokens, keys and records
    /// then cross the network in clear: only for a network the caller trusts end to end.
    ///
    /// # Errors
    /// As [`Client::new`], without [`ClientError::InsecureBaseUrl`].
    pub fn new_insecure_http(base_url: &str) -> Result<Self, ClientError> {
        Self::build(base_url, true)
    }

    fn build(base_url: &str, allow_plain_http: bool) -> Result<Self, ClientError> {
        let base = check_base_url(base_url, allow_plain_http)?;
        let http = http_client(is_this_machine(base))
            .map_err(|source| ClientError::Transport { source, idempotency_key: None })?;
        let policy = RetryPolicy::default();
        let transport = Transport {
            http,
            policy,
            timeout: DEFAULT_TIMEOUT,
            max_body: DEFAULT_MAX_BODY,
            max_success_body: None,
            held_body_wait: HELD_BODY_WAIT,
        };
        Ok(Self {
            base: Arc::from(base),
            transport,
            session: Arc::new(SessionState::new()),
            record_key: None,
            binding: None,
            links: Arc::new(LinkMemory::default()),
        })
    }

    /// The same client signing every call with the API key `key` of tenant `tenant` (its name).
    #[must_use]
    pub fn with_api_key(self, tenant: &str, key: &str) -> Self {
        let credentials = Credentials::ApiKey { tenant: tenant.to_owned(), key: key.to_owned() };
        self.session.with(|store| store.set(credentials));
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

    /// The same client reading answer bodies of at most `bytes` ([`DEFAULT_MAX_BODY`] unless
    /// set); a larger one fails with [`ClientError::BodyTooLarge`].
    #[must_use]
    pub fn with_max_body(mut self, bytes: usize) -> Self {
        self.transport.max_body = bytes;
        self
    }

    /// A clone reading the body of a successful answer up to `bytes`, in place of the client's
    /// limit, which still bounds every other answer (so a refusal keeps its code): a download's
    /// own limit.
    pub(crate) fn with_success_body_limit(&self, bytes: usize) -> Self {
        let mut limited = self.clone();
        limited.transport.max_success_body = Some(bytes);
        limited
    }

    /// A clone whose record writes (create, replace, update, delete, typed or not) and
    /// attachment writes (attach, delete a file) send `key` instead of a fresh one: for sending
    /// one change again, with the key a failed write gave back ([`ClientError::idempotency_key`])
    /// or one the caller made and kept. Use it for that one change only: the server refuses a
    /// key reused for a different request.
    #[must_use]
    pub fn with_idempotency_key(&self, key: IdempotencyKey) -> Self {
        Self { record_key: Some(key), ..self.clone() }
    }

    /// Whether the client has credentials (a session or an API key).
    pub fn is_signed_in(&self) -> bool {
        self.session.with(|store| store.credentials().bearer().is_some())
    }

    /// A call to `path` of this server.
    pub(crate) fn call(
        &self,
        method: Method,
        path: &str,
        (signature, body): (Signature, Option<Vec<u8>>),
    ) -> Call {
        Call { method, url: format!("{}{path}", self.base), signature, body, precondition: None }
    }

    /// The bearer signature of a record call. A bound clone checks that the store still holds
    /// its lineage's credentials and reads them under the same lock, so it never signs with a
    /// successor's.
    ///
    /// # Errors
    /// [`ClientError::SessionChanged`] for a bound clone whose credentials were replaced;
    /// [`ClientError::NotSignedIn`] without credentials.
    pub(crate) fn signed(&self) -> Result<Signature, ClientError> {
        self.session.with(|store| {
            self.check_binding(store)?;
            store.credentials().bearer().map(Signature::Bearer).ok_or(ClientError::NotSignedIn)
        })
    }

    /// The bearer signature of a call only a signed-in person may make (the two-factor calls):
    /// as [`Client::signed`], but only with a session's access token, never an API key, which
    /// the server refuses there.
    ///
    /// # Errors
    /// [`ClientError::SessionChanged`] for a bound clone whose credentials were replaced;
    /// [`ClientError::NotSignedIn`] without a session (no credentials, or an API key).
    pub(crate) fn signed_session(&self) -> Result<Signature, ClientError> {
        self.session.with(|store| {
            self.check_binding(store)?;
            let credentials = store.credentials();
            let bearer = credentials.session().and_then(|_| credentials.bearer());
            bearer.map(Signature::Bearer).ok_or(ClientError::NotSignedIn)
        })
    }

    /// Whether `store` still holds the credentials this clone is bound to (always, unbound).
    ///
    /// # Errors
    /// [`ClientError::SessionChanged`] when a sign-in, sign-out or API key replaced them.
    pub(crate) fn check_binding(&self, store: &Store) -> Result<(), ClientError> {
        match self.binding {
            Some(lineage) if store.stamp().lineage != lineage => Err(ClientError::SessionChanged),
            Some(_) | None => Ok(()),
        }
    }

    /// Whether this clone is bound to one lineage's credentials.
    pub(crate) fn is_bound(&self) -> bool {
        self.binding.is_some()
    }

    /// A clone bound to the lineage `lineage`: it signs and refreshes only with its credentials.
    pub(crate) fn bound_to(&self, lineage: u64) -> Self {
        Self { binding: Some(lineage), ..self.clone() }
    }

    /// The link ids the typed layer remembers, shared by clones.
    pub(crate) fn link_memory(&self) -> &LinkMemory {
        &self.links
    }

    /// The state clones share.
    pub(crate) fn session_state(&self) -> &SessionState {
        &self.session
    }

    /// The base URL, checked and without a trailing `/`.
    pub(crate) fn base_url(&self) -> &str {
        &self.base
    }

    /// The transport's settings: retry policy, timeout and body limit.
    pub(crate) fn transport(&self) -> &Transport {
        &self.transport
    }

    /// Sends a call to a sign-in or two-factor route with its retries, without an idempotency
    /// key: the server takes none there (`erpcraft-server`'s `auth/routes.rs`: sign-in and
    /// refresh issue new tokens a replay would hand out spent, and signing out twice changes
    /// nothing; `two_factor/routes.rs`: a code works once). So nothing can fail before the
    /// request is sent, and a `POST` is tried again only after a failure that certainly sent
    /// nothing (the transport's rule for a write without a key).
    ///
    /// # Errors
    /// [`ClientError::Transport`] and [`ClientError::BodyTooLarge`].
    pub(crate) async fn exchange(&self, call: Call) -> Result<Answer, ClientError> {
        self.transport.send(&prepare(call, None)).await
    }

    /// As [`Client::exchange`] for a record route: a write sends the caller's key when this
    /// clone has one ([`Client::with_idempotency_key`]).
    ///
    /// # Errors
    /// As [`Client::exchange`].
    pub(crate) async fn exchange_record(&self, call: Call) -> Result<Answer, ClientError> {
        self.exchange_record_as(call, Media::JSON).await
    }

    /// As [`Client::exchange_record`], asking for and sending `media`'s types: an attachment
    /// route's upload (raw bytes) or download (any type). The key, the retries and what they
    /// tell about the outcome are a record write's.
    ///
    /// # Errors
    /// As [`Client::exchange`].
    pub(crate) async fn exchange_record_as(
        &self,
        call: Call,
        media: Media,
    ) -> Result<Answer, ClientError> {
        let key = match (&self.record_key, is_write(&call.method)) {
            (_, false) => None,
            (Some(key), true) => Some(key.clone()),
            (None, true) => Some(IdempotencyKey::random()?),
        };
        self.transport.send(&prepare_as(call, key, media)).await
    }
}

/// The base URL without a trailing `/`, if it is one the client may use.
fn check_base_url(base_url: &str, allow_plain_http: bool) -> Result<&str, ClientError> {
    let invalid = || ClientError::InvalidBaseUrl(base_url.to_owned());
    let url = Url::parse(base_url).map_err(|_| invalid())?;
    let plain = url.query().is_none() && url.fragment().is_none();
    if !matches!(url.scheme(), "http" | "https") || !plain || url.cannot_be_a_base() {
        return Err(invalid());
    }
    let loopback = url.host_str().is_some_and(is_loopback);
    if url.scheme() == "http" && !loopback && !allow_plain_http {
        return Err(ClientError::InsecureBaseUrl(base_url.to_owned()));
    }
    Ok(base_url.trim_end_matches('/'))
}

/// Whether `host` (as a URL writes it, an IPv6 address in brackets) is this machine.
fn is_loopback(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let address = host.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')).unwrap_or(host);
    address.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// Whether the checked base URL `base` names this machine.
fn is_this_machine(base: &str) -> bool {
    Url::parse(base).is_ok_and(|url| url.host_str().is_some_and(is_loopback))
}

/// The HTTP client: natively, one that follows no redirect, so a token never reaches a host or
/// scheme it was not given to. A server on this machine (`direct`) is reached without the
/// system's proxy: plain HTTP is allowed there only because nothing leaves the machine, and a
/// proxy would be handed the sign-in body in clear.
#[cfg(not(target_arch = "wasm32"))]
fn http_client(direct: bool) -> Result<reqwest::Client, reqwest::Error> {
    let builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    let builder = if direct { builder.no_proxy() } else { builder };
    builder.build()
}

/// The HTTP client: in a browser `fetch` handles redirects (and drops `Authorization` on one to
/// another origin); reqwest offers no redirect policy there.
#[cfg(target_arch = "wasm32")]
fn http_client(_direct: bool) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder().build()
}

/// `value` as a JSON body.
///
/// # Errors
/// [`ClientError::Convert`] if it cannot be written as JSON.
pub(crate) fn to_json<T: Serialize>(value: &T) -> Result<Option<Vec<u8>>, ClientError> {
    serde_json::to_vec(value)
        .map(Some)
        .map_err(|source| ClientError::Convert { source, idempotency_key: None })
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
    fn plain_http_is_taken_only_to_this_machine_unless_asked_for_by_name() {
        for url in ["http://localhost:8000", "http://127.0.0.1", "http://[::1]:8080/erp"] {
            assert!(Client::new(url).is_ok(), "{url}");
        }
        for url in ["http://erp.example", "http://10.0.0.5", "http://localhost.example"] {
            assert!(matches!(Client::new(url), Err(ClientError::InsecureBaseUrl(_))), "{url}");
            assert!(Client::new_insecure_http(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn only_a_server_on_this_machine_is_reached_without_the_proxy() {
        for url in ["http://localhost:8000", "https://127.0.0.1", "http://[::1]:8080/erp"] {
            assert!(is_this_machine(url), "{url}");
        }
        for url in ["https://erp.example", "http://10.0.0.5", "http://localhost.example"] {
            assert!(!is_this_machine(url), "{url}");
        }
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
    fn a_kept_key_is_used_only_by_the_clone_it_was_given_to() {
        let client = Client::new("https://erp.example").unwrap();
        let key = IdempotencyKey::parse("change-7").unwrap();
        let keyed = client.with_idempotency_key(key.clone());
        assert_eq!(keyed.record_key, Some(key));
        assert_eq!(client.record_key, None);
    }
}
