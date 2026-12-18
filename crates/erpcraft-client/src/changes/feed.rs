// SPDX-License-Identifier: AGPL-3.0-only
//! [`ChangeFeed`]: the caller's handle on one change-feed connection, made with its
//! [`FeedDriver`] by [`Client::changes`]. The handle adds subscriptions; the driver is a future
//! the caller runs, which owns the socket. Dropping the handle closes the socket and ends every
//! subscription.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use erpcraft_api::{Change, FeedCursor, FieldFilter, Target};
use futures_channel::oneshot;

use super::auth::Origin;
use super::command::{Commands, Key, Request};
use super::driver::FeedDriver;
use super::frame::check_subscribe_fits;
use super::limits::{give_back_place, take_place};
use super::slot::{Outlet, Slot};
use super::subscription::Subscription;
use super::url::feed_url;
use crate::client::Client;
use crate::error::ClientError;
use crate::path::collection_path;
use crate::typed::ApiRecord;

/// What a subscription yields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedEvent {
    /// The server took the subscription: every change from here on will be delivered. Yielded
    /// once, first; read the records the subscription watches after it (see
    /// [`Subscription::live`]), so no change falls between the read and the first event. Not
    /// yielded again after a reconnect or a pause, which resume from where the subscription was
    /// and miss nothing.
    Live,
    /// A record the subscription watches changed: which record, what happened and which
    /// fields. Read the record through the record calls for its new values.
    Changed(Change),
    /// The feed could not tell every change since the last event (it fell too far behind):
    /// read the records the subscription watches again. Later events follow on from here.
    Reset,
}

/// What the handle and its subscriptions share.
#[derive(Debug)]
pub(crate) struct FeedShared {
    /// Requests to the driver, bounded by the subscriptions alive.
    pub(crate) commands: Commands,
    /// Subscriptions alive, at most [`erpcraft_api::MAX_SUBSCRIPTIONS`].
    pub(crate) live: AtomicUsize,
    /// The next subscription number.
    next_key: AtomicU64,
}

impl FeedShared {
    /// No subscription yet.
    fn new() -> Self {
        let commands = Commands::default();
        Self { commands, live: AtomicUsize::new(0), next_key: AtomicU64::new(0) }
    }

    /// Shared state whose driver is already gone, for the tests of a lone subscription.
    #[cfg(test)]
    pub(crate) fn detached() -> Arc<Self> {
        let shared = Self::new();
        shared.live.store(1, Ordering::Relaxed);
        drop(shared.commands.close());
        Arc::new(shared)
    }
}

/// One connection to the server's change feed, shared by up to
/// [`erpcraft_api::MAX_SUBSCRIPTIONS`] subscriptions. It does nothing until its
/// [`FeedDriver::run`] runs; dropping it closes the connection and ends its subscriptions.
pub struct ChangeFeed {
    shared: Arc<FeedShared>,
    /// Dropped with the feed, which tells the driver to stop.
    _closer: oneshot::Sender<()>,
}

impl Client {
    /// A change feed for the client's current credentials, and the driver that runs it. Run the
    /// driver on the caller's executor (natively `tokio::spawn(driver.run())`, in a browser
    /// `wasm_bindgen_futures::spawn_local`): it connects to the WebSocket at
    /// [`erpcraft_api::CHANGES_PATH`], authenticates, keeps the subscriptions, reconnects and
    /// re-authenticates by itself. The feed belongs to the credentials it was made with: after
    /// a sign-out or another sign-in it closes, ending its subscriptions with
    /// [`ClientError::CredentialsChanged`].
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without credentials.
    pub fn changes(&self) -> Result<(ChangeFeed, FeedDriver), ClientError> {
        let url = feed_url(self.base_url())?;
        let origin = self.session_state().with(|store| Origin::current(store));
        let origin = origin.ok_or(ClientError::NotSignedIn)?;
        let (closer, closed) = oneshot::channel();
        let shared = Arc::new(FeedShared::new());
        let driver = FeedDriver::new(self.clone(), (url, origin), (Arc::clone(&shared), closed));
        Ok((ChangeFeed { shared, _closer: closer }, driver))
    }
}

impl ChangeFeed {
    /// Watches `target`. Events come from the moment the server takes the subscription, which
    /// the subscription signals with [`FeedEvent::Live`]. To show records and keep them
    /// current: subscribe, wait for [`Subscription::live`], then read the records through the
    /// record calls, then apply the events that follow; a change made before the read is in
    /// the read, one made after it comes as an event.
    ///
    /// # Errors
    /// [`ClientError::InvalidPath`] for a record type path the server cannot route;
    /// [`ClientError::SubscriptionTooLarge`] for a target whose subscribe message is larger than
    /// the server takes; [`ClientError::TooManySubscriptions`] when the feed already holds
    /// [`erpcraft_api::MAX_SUBSCRIPTIONS`]; [`ClientError::FeedEnded`] once the driver has
    /// stopped.
    pub fn subscribe(&self, target: Target) -> Result<Subscription, ClientError> {
        self.start(target, None)
    }

    /// Watches `target` again from `after`, the cursor a subscription that ended with
    /// [`ClientError::FeedRefused`] gave back ([`ClientError::resume_cursor`]): the server sends
    /// what followed `after` (or a [`FeedEvent::Reset`] if it no longer can), after
    /// [`FeedEvent::Live`], so nothing is missed in between.
    ///
    /// # Errors
    /// As [`ChangeFeed::subscribe`].
    pub fn subscribe_after(
        &self,
        target: Target,
        after: FeedCursor,
    ) -> Result<Subscription, ClientError> {
        self.start(target, Some(after))
    }

    /// Checks `target` locally, takes a place and hands the subscription to the driver.
    fn start(
        &self,
        target: Target,
        after: Option<FeedCursor>,
    ) -> Result<Subscription, ClientError> {
        collection_path(target.path())?;
        check_subscribe_fits(&target, after.as_ref())?;
        take_place(&self.shared.live)?;
        let key: Key = self.shared.next_key.fetch_add(1, Ordering::Relaxed);
        let slot = Arc::new(Slot::default());
        let outlet = Outlet::new(Arc::clone(&slot));
        let request = Request { key, target, after, outlet };
        if let Err(refused) = self.shared.commands.subscribe(request) {
            give_back_place(&self.shared.live);
            drop(refused);
            return Err(ClientError::FeedEnded);
        }
        Ok(Subscription::new(key, slot, Arc::clone(&self.shared)))
    }

    /// Watches every record of the record type at `path` (`companies`).
    ///
    /// # Errors
    /// As [`ChangeFeed::subscribe`].
    pub fn subscribe_record_type(&self, path: &str) -> Result<Subscription, ClientError> {
        self.subscribe(Target::RecordType { path: path.to_owned() })
    }

    /// Watches the record `record_id` of the record type at `path`.
    ///
    /// # Errors
    /// As [`ChangeFeed::subscribe`].
    pub fn subscribe_record(
        &self,
        path: &str,
        record_id: i64,
    ) -> Result<Subscription, ClientError> {
        self.subscribe(Target::Record { path: path.to_owned(), record_id })
    }

    /// Watches the records of the record type at `path` that match every one of `filters`, as a
    /// list screen shows them: an event comes for a record that matches after its change, and
    /// for one that no longer does with [`Change::left`] set (drop it); a delete always comes
    /// for a record that may have been in the list. At most [`erpcraft_api::MAX_FILTERS`]
    /// filters; the server refuses a filter on a field the record type lacks, a table field or
    /// a secret ([`ClientError::FeedRefused`], `BAD_REQUEST`).
    ///
    /// # Errors
    /// As [`ChangeFeed::subscribe`].
    pub fn subscribe_list(
        &self,
        path: &str,
        filters: Vec<FieldFilter>,
    ) -> Result<Subscription, ClientError> {
        self.subscribe(Target::List { path: path.to_owned(), filters })
    }

    /// Watches every record of `T` (at [`ApiRecord::PATH`]).
    ///
    /// # Errors
    /// As [`ChangeFeed::subscribe`].
    pub fn subscribe_records<T: ApiRecord>(&self) -> Result<Subscription, ClientError> {
        self.subscribe_record_type(T::PATH)
    }

    /// Watches the record `record_id` of `T`.
    ///
    /// # Errors
    /// As [`ChangeFeed::subscribe`].
    pub fn subscribe_record_of<T: ApiRecord>(
        &self,
        record_id: i64,
    ) -> Result<Subscription, ClientError> {
        self.subscribe_record(T::PATH, record_id)
    }
}

impl fmt::Debug for ChangeFeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let live = self.shared.live.load(Ordering::Relaxed);
        formatter.debug_struct("ChangeFeed").field("subscriptions", &live).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::MAX_SUBSCRIPTIONS;

    use super::*;

    fn signed_in() -> Client {
        Client::new("https://erp.example").unwrap().with_api_key("acme", "secret-key")
    }

    #[test]
    fn a_feed_needs_credentials() {
        let anonymous = Client::new("https://erp.example").unwrap();
        assert!(matches!(anonymous.changes(), Err(ClientError::NotSignedIn)));
    }

    #[test]
    fn the_subscription_cap_is_refused_locally() {
        let (feed, _driver) = signed_in().changes().unwrap();
        let subscribe = |_: usize| feed.subscribe_record_type("companies").unwrap();
        let held: Vec<Subscription> = (0..MAX_SUBSCRIPTIONS).map(subscribe).collect();
        let refused = feed.subscribe_record("companies", 1);
        assert!(matches!(refused, Err(ClientError::TooManySubscriptions { limit: 64 })));
        drop(held);
        assert!(feed.subscribe_record("companies", 1).is_ok());
    }

    #[test]
    fn a_path_the_server_cannot_route_is_refused() {
        let (feed, _driver) = signed_in().changes().unwrap();
        let refused = feed.subscribe_record_type("../auth");
        assert!(matches!(refused, Err(ClientError::InvalidPath(_))));
        assert!(format!("{feed:?}").contains("subscriptions: 0"));
    }

    #[test]
    fn a_list_subscription_is_checked_like_any_other() {
        let (feed, _driver) = signed_in().changes().unwrap();
        let open = vec![FieldFilter::eq("tax_id", "OPEN")];
        assert!(feed.subscribe_list("companies", open.clone()).is_ok());
        let refused = feed.subscribe_list("../auth", open);
        assert!(matches!(refused, Err(ClientError::InvalidPath(_))));
        let long = vec![FieldFilter::eq("tax_id", "a".repeat(20_000))];
        let refused = feed.subscribe_list("companies", long);
        assert!(matches!(refused, Err(ClientError::SubscriptionTooLarge { .. })), "{refused:?}");
    }

    #[test]
    fn a_stopped_driver_takes_no_subscription() {
        let (feed, driver) = signed_in().changes().unwrap();
        drop(driver);
        let refused = feed.subscribe_record_type("companies");
        assert!(matches!(refused, Err(ClientError::FeedEnded)));
        assert!(format!("{feed:?}").contains("subscriptions: 0"));
    }

    #[test]
    fn a_target_too_large_for_the_server_is_refused_before_it_takes_a_place() {
        let (feed, _driver) = signed_in().changes().unwrap();
        let long_path = "a".repeat(20_000);
        let refused = feed.subscribe_record_type(&long_path);
        let Err(ClientError::SubscriptionTooLarge { length, limit }) = refused else {
            panic!("{refused:?}");
        };
        assert!(length > 20_000 && limit == 16_384, "{length} {limit}");
        assert!(format!("{feed:?}").contains("subscriptions: 0"));
    }

    #[test]
    fn subscribing_and_dropping_without_a_running_driver_keeps_nothing() {
        let (feed, _driver) = signed_in().changes().unwrap();
        for _ in 0..1_000 {
            drop(feed.subscribe_record_type("companies").unwrap());
        }
        assert_eq!(feed.shared.commands.waiting(), 0);
        assert!(format!("{feed:?}").contains("subscriptions: 0"));
    }

    #[test]
    fn debug_never_shows_the_key() {
        let (feed, driver) = signed_in().changes().unwrap();
        let shown = format!("{feed:?} {driver:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }
}
