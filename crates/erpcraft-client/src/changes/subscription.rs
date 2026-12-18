// SPDX-License-Identifier: AGPL-3.0-only
//! [`Subscription`]: what the caller reads a subscription's events from, as a
//! [`futures_util::Stream`] or with [`Subscription::next`], and [`Subscription::live`] to wait
//! until the server took it. Dropping it unsubscribes.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_util::Stream;

use super::command::Key;
use super::feed::{FeedEvent, FeedShared};
use super::limits::give_back_place;
use super::slot::{Item, Slot};
use crate::error::ClientError;

/// One subscription of a [`crate::ChangeFeed`]: a stream of [`FeedEvent`]s in the order the
/// server sent them, none twice, also across reconnects. The first is [`FeedEvent::Live`] once
/// the server took it. It ends (`None`) when the feed is dropped or its driver stops; an error
/// is its last item: the server refused or ended it ([`ClientError::FeedRefused`], whose
/// [`ClientError::resume_cursor`] says where to watch again from), the credentials
/// changed ([`ClientError::CredentialsChanged`]) or the feed stopped for good
/// ([`ClientError::FeedClosed`]). Dropping it unsubscribes.
pub struct Subscription {
    key: Key,
    slot: Arc<Slot>,
    feed: Arc<FeedShared>,
    /// An event [`Subscription::live`] read in place of `Live`, given back by the next read.
    held: Option<FeedEvent>,
}

impl Subscription {
    /// The subscription numbered `key`, reading `slot`.
    pub(crate) fn new(key: Key, slot: Arc<Slot>, feed: Arc<FeedShared>) -> Self {
        Self { key, slot, feed, held: None }
    }

    /// The next event; `None` once the subscription has ended.
    pub async fn next(&mut self) -> Option<Result<FeedEvent, ClientError>> {
        std::future::poll_fn(|context| self.poll_item(context)).await
    }

    /// Waits until the server took the subscription ([`FeedEvent::Live`], which it consumes):
    /// call it once, right after subscribing, then read the records through the record calls,
    /// then read the events that follow. No change falls between the read and the events.
    ///
    /// The server sends no event before `Live`; should one come anyway, the subscription is
    /// evidently live: this returns `Ok` and the event is kept for the next read, and the late
    /// `Live` comes later as an ordinary item.
    ///
    /// # Errors
    /// The subscription's error when it ended before going live (the server refused it,
    /// [`ClientError::FeedRefused`], or the feed stopped); [`ClientError::FeedEnded`] when it
    /// ended without one (the feed or its driver was dropped).
    pub async fn live(&mut self) -> Result<(), ClientError> {
        match self.next().await {
            Some(Ok(FeedEvent::Live)) => Ok(()),
            Some(Ok(early)) => {
                self.held = Some(early);
                Ok(())
            }
            Some(Err(error)) => Err(error),
            None => Err(ClientError::FeedEnded),
        }
    }

    /// The held event, else the slot's next, asking the driver to resume after a full buffer
    /// was read.
    fn poll_item(&mut self, context: &Context<'_>) -> Poll<Item> {
        if let Some(event) = self.held.take() {
            return Poll::Ready(Some(Ok(event)));
        }
        let read = self.slot.read(context);
        // A driver that stopped between the read and the resume has ended the slot, perhaps
        // with an error: read it again so that error is not lost behind an early end.
        if read.resume && !self.feed.commands.resume(self.key) {
            return self.slot.read(context).poll;
        }
        read.poll
    }
}

impl Stream for Subscription {
    type Item = Result<FeedEvent, ClientError>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().poll_item(context)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // Never waits and is never lost: bounded by the feed's subscriptions (`command.rs`).
        self.feed.commands.drop_subscription(self.key);
        give_back_place(&self.feed.live);
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Subscription").field("key", &self.key).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::task::Waker;

    use erpcraft_api::{ApiError, Change, ErrorCode, Operation};

    use super::*;
    use crate::changes::slot::Outlet;

    /// A subscription and the driver's side of its buffer, with no driver.
    fn subscription() -> (Subscription, Outlet) {
        let slot = Arc::new(Slot::default());
        let outlet = Outlet::new(Arc::clone(&slot));
        (Subscription::new(1, slot, FeedShared::detached()), outlet)
    }

    /// Polls `future` once; every test here has its answer buffered already.
    fn poll_once<T>(future: impl Future<Output = T>) -> Poll<T> {
        std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop()))
    }

    fn changed() -> FeedEvent {
        FeedEvent::Changed(Change {
            path: "companies".to_owned(),
            record_id: 3,
            operation: Operation::Change,
            fields: vec!["abbr".to_owned()],
            at: "2026-12-11T10:00:00Z".to_owned(),
            left: false,
        })
    }

    #[test]
    fn live_returns_at_live_and_the_events_follow() {
        let (mut subscription, outlet) = subscription();
        assert!(poll_once(subscription.live()).is_pending(), "not live yet");
        assert!(outlet.deliver(FeedEvent::Live));
        assert!(outlet.deliver(changed()));
        assert!(matches!(poll_once(subscription.live()), Poll::Ready(Ok(()))));
        let next = poll_once(subscription.next());
        assert!(matches!(next, Poll::Ready(Some(Ok(event))) if event == changed()));
    }

    #[test]
    fn a_subscription_refused_before_going_live_gives_the_refusal() {
        let (mut subscription, outlet) = subscription();
        let error = ApiError::new(ErrorCode::NotFound, "No such record type.");
        outlet.end(Some(ClientError::FeedRefused { error, cursor: None }));
        let Poll::Ready(Err(refused)) = poll_once(subscription.live()) else { panic!("refused") };
        assert_eq!(refused.code(), Some(ErrorCode::NotFound));
    }

    #[test]
    fn a_subscription_ended_without_an_error_is_not_live() {
        let (mut subscription, outlet) = subscription();
        drop(outlet);
        let ended = poll_once(subscription.live());
        assert!(matches!(ended, Poll::Ready(Err(ClientError::FeedEnded))));
    }

    #[test]
    fn an_event_before_live_counts_as_live_and_is_kept_for_the_next_read() {
        let (mut subscription, outlet) = subscription();
        assert!(outlet.deliver(changed()));
        assert!(outlet.deliver(FeedEvent::Live));
        assert!(matches!(poll_once(subscription.live()), Poll::Ready(Ok(()))));
        let first = poll_once(subscription.next());
        assert!(matches!(first, Poll::Ready(Some(Ok(event))) if event == changed()));
        let second = poll_once(subscription.next());
        assert!(matches!(second, Poll::Ready(Some(Ok(FeedEvent::Live)))));
    }
}
