// SPDX-License-Identifier: AGPL-3.0-only
//! [`OidcClient`]: the calls a server makes, and what it remembers between them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::address::document_url;
use crate::cache::Entry;
use crate::crypto;
use crate::document::ProviderDocument;
use crate::error::{OidcError, Resource, TokenRefusal};
use crate::exchange::exchange;
use crate::http::{Http, HttpLimits};
use crate::keys::KeySet;
use crate::secret::ClientSecret;
use crate::time::UnixTime;
use crate::token::{Expected, Identity, SubjectSource, check, read_claims, signing_key};

/// How often the keys are fetched again, at most, because a token names one that is not among
/// them: once a minute, so made-up tokens cannot make this server hammer the provider.
const KEYS_AGAIN_SECS: i64 = 60;

/// A provider as an organisation set it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    /// The issuer, exactly as the provider's published document writes it.
    pub issuer: String,
    /// The application's id at the provider.
    pub client_id: String,
    /// Which claim is the person's stable id.
    pub subject: SubjectSource,
}

/// What is exchanged for an identity. It holds secrets, so it has no `Debug`.
pub struct Redemption<'a> {
    /// The code the provider sent back through the browser.
    pub code: &'a str,
    /// The address the browser was sent back to, as the authorization request named it.
    pub redirect_uri: &'a str,
    /// The verifier whose challenge the authorization request carried.
    pub code_verifier: &'a str,
    /// The nonce the authorization request carried.
    pub nonce: &'a str,
    /// The application's secret.
    pub client_secret: &'a ClientSecret,
}

/// The client of every provider: one HTTP client, and each provider's document and keys kept for
/// an hour. Share one for the whole process.
pub struct OidcClient {
    http: Http,
    entries: Mutex<HashMap<String, Arc<Entry>>>,
}

impl OidcClient {
    /// A client with the usual limits.
    ///
    /// # Errors
    /// As [`OidcClient::with_limits`].
    pub fn new() -> Result<Self, OidcError> {
        Self::with_limits(HttpLimits::default())
    }

    /// A client with `limits`. Installs this crate's signature back end for the process; making
    /// a second client is harmless.
    ///
    /// # Errors
    /// [`OidcError::SignaturesTaken`] if another back end was installed first, or
    /// [`OidcError::HttpClient`].
    pub fn with_limits(limits: HttpLimits) -> Result<Self, OidcError> {
        crypto::install()?;
        Ok(Self { http: Http::new(limits)?, entries: Mutex::new(HashMap::new()) })
    }

    /// The published document of the provider `issuer`, at most an hour old at `now`.
    ///
    /// # Errors
    /// [`OidcError`]: the provider is out of reach, or its document is not usable.
    pub async fn discover(
        &self,
        issuer: &str,
        now: UnixTime,
    ) -> Result<Arc<ProviderDocument>, OidcError> {
        let (url, document_url) = document_url(issuer).ok_or(OidcError::InvalidIssuer)?;
        let fetch = async {
            let body = self.http.get(Resource::Document, &document_url).await?;
            ProviderDocument::read(&body, (issuer, &url))
        };
        let entry = self.entry(issuer);
        let mut document = entry.document.lock().await;
        document.get_or_fetch((Resource::Document, now), fetch).await
    }

    /// Exchanges the code of `redemption` at `provider` and checks the id token it gives, in
    /// full, at `now`: who signed in.
    ///
    /// # Errors
    /// [`OidcError`]; [`OidcError::kind`] says whether the provider is out of reach, something
    /// is set up wrongly, or this sign-in is refused.
    pub async fn redeem(
        &self,
        provider: &Provider,
        redemption: &Redemption<'_>,
        now: UnixTime,
    ) -> Result<Identity, OidcError> {
        let document = self.discover(&provider.issuer, now).await?;
        let token = exchange(&self.http, &document, (&provider.client_id, redemption)).await?;
        let (key_id, algorithm) = signing_key(token.expose())?;
        let keys = self.keys_with(&key_id, (&provider.issuer, &document), now).await?;
        let claims = read_claims(token.expose(), keys.find(&key_id, algorithm)?, algorithm)?;
        let expected = Expected { provider, nonce: redemption.nonce, now };
        Ok(check(claims, &expected)?)
    }

    /// The provider's keys, fetched again if `key_id` is not among them and they were not
    /// fetched in the last minute.
    async fn keys_with(
        &self,
        key_id: &str,
        (issuer, document): (&str, &ProviderDocument),
        now: UnixTime,
    ) -> Result<Arc<KeySet>, OidcError> {
        let fetch = || async {
            let body = self.http.get(Resource::Keys, &document.keys).await?;
            KeySet::read(&body)
        };
        let entry = self.entry(issuer);
        let mut keys = entry.keys.lock().await;
        let held = keys.get_or_fetch((Resource::Keys, now), fetch()).await?;
        if held.has(key_id) {
            return Ok(held);
        }
        if keys.asked_within(KEYS_AGAIN_SECS, now) {
            return Err(TokenRefusal::UnknownKey.into());
        }
        keys.fetch(now, fetch()).await
    }

    /// What is remembered of `issuer`.
    fn entry(&self, issuer: &str) -> Arc<Entry> {
        // The map is never left half-changed, so one a panicking thread held is still good.
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(entries.entry(issuer.to_owned()).or_default())
    }
}
