// SPDX-License-Identifier: AGPL-3.0-only
//! What is remembered of each provider: its published document and its keys, for an hour.
//!
//! Each sits behind a lock held while it is fetched, so many sign-ins at once make one fetch and
//! the others wait for it. After a fetch that failed, the provider is left alone for a few
//! seconds: those who waited are answered at once instead of each waiting for a time-out of its
//! own.

use std::future::Future;
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::document::ProviderDocument;
use crate::error::{OidcError, Resource};
use crate::keys::KeySet;
use crate::time::UnixTime;

/// How long a document or a set of keys is used: an hour.
const LIFETIME_SECS: i64 = 3_600;

/// How long a provider is left alone after a fetch failed: longer than a request may take.
const FAILURE_PAUSE_SECS: i64 = 10;

/// What is remembered of one provider.
#[derive(Default)]
pub(crate) struct Entry {
    /// Its published document.
    pub(crate) document: Mutex<Cached<ProviderDocument>>,
    /// Its keys.
    pub(crate) keys: Mutex<Cached<KeySet>>,
}

/// One thing the provider publishes, when it was fetched, and when it was last asked for.
pub(crate) struct Cached<T> {
    value: Option<(Arc<T>, UnixTime)>,
    failed_at: Option<UnixTime>,
    asked_at: Option<UnixTime>,
}

impl<T> Default for Cached<T> {
    fn default() -> Self {
        Self { value: None, failed_at: None, asked_at: None }
    }
}

impl<T> Cached<T> {
    /// The value, if it is less than an hour old.
    pub(crate) fn fresh(&self, now: UnixTime) -> Option<Arc<T>> {
        let (value, fetched_at) = self.value.as_ref()?;
        now.is_within(LIFETIME_SECS, *fetched_at).then(|| Arc::clone(value))
    }

    /// Whether the provider was asked less than `seconds` ago, with whatever result.
    pub(crate) fn asked_within(&self, seconds: i64, now: UnixTime) -> bool {
        self.asked_at.is_some_and(|asked_at| now.is_within(seconds, asked_at))
    }

    /// The value while it is fresh, or a newly fetched one.
    ///
    /// # Errors
    /// [`OidcError::Paused`] just after a failed fetch, or `fetch`'s own error.
    pub(crate) async fn get_or_fetch<F>(
        &mut self,
        (resource, now): (Resource, UnixTime),
        fetch: F,
    ) -> Result<Arc<T>, OidcError>
    where
        F: Future<Output = Result<T, OidcError>>,
    {
        if let Some(value) = self.fresh(now) {
            return Ok(value);
        }
        if self.failed_at.is_some_and(|failed_at| now.is_within(FAILURE_PAUSE_SECS, failed_at)) {
            return Err(OidcError::Paused(resource));
        }
        self.fetch(now, fetch).await
    }

    /// A newly fetched value, fresh or not; the one held stays if the fetch fails.
    ///
    /// # Errors
    /// `fetch`'s own.
    pub(crate) async fn fetch<F>(&mut self, now: UnixTime, fetch: F) -> Result<Arc<T>, OidcError>
    where
        F: Future<Output = Result<T, OidcError>>,
    {
        self.asked_at = Some(now);
        match fetch.await {
            Ok(value) => {
                let value = Arc::new(value);
                self.value = Some((Arc::clone(&value), now));
                self.failed_at = None;
                Ok(value)
            }
            Err(error) => {
                self.failed_at = Some(now);
                Err(error)
            }
        }
    }
}
