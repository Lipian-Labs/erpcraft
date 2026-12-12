// SPDX-License-Identifier: AGPL-3.0-only
//! [`Subscription`]: what the caller reads a subscription's events from, as a
//! [`futures_util::Stream`] or with [`Subscription::next`]. Dropping it unsubscribes.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_util::Stream;

use super::command::{Command, Key};
use super::feed::{FeedEvent, FeedShared};
use super::limits::give_back_place;
use super::slot::{Item, Slot};
use crate::error::ClientError;

/// One subscription of a [`crate::ChangeFeed`]: a stream of [`FeedEvent`]s in the order the
/// server sent them, none twice, also across reconnects. It ends (`None`) when the feed is
/// dropped or its driver stops; an error is its last item: the server refused it
/// ([`ClientError::FeedRefused`]), the credentials changed ([`ClientError::CredentialsChanged`])
/// or the feed stopped for good ([`ClientError::FeedClosed`]). Dropping it unsubscribes.
pub struct Subscription {
    key: Key,
    slot: Arc<Slot>,
    feed: Arc<FeedShared>,
}

impl Subscription {
    /// The subscription numbered `key`, reading `slot`.
    pub(crate) fn new(key: Key, slot: Arc<Slot>, feed: Arc<FeedShared>) -> Self {
        Self { key, slot, feed }
    }

    /// The next event; `None` once the subscription has ended.
    pub async fn next(&mut self) -> Option<Result<FeedEvent, ClientError>> {
        std::future::poll_fn(|context| self.poll_item(context)).await
    }

    /// Reads the slot, asking the driver to resume after a full buffer was read.
    fn poll_item(&self, context: &Context<'_>) -> Poll<Item> {
        let read = self.slot.read(context);
        // A driver that stopped has ended the slot too; nothing is left to resume.
        if read.resume && !self.feed.send(Command::Resume(self.key)) {
            return Poll::Ready(None);
        }
        read.poll
    }
}

impl Stream for Subscription {
    type Item = Result<FeedEvent, ClientError>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.poll_item(context)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // A driver that stopped needs no unsubscribe.
        let _ = self.feed.send(Command::Unsubscribe(self.key));
        give_back_place(&self.feed.live);
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Subscription").field("key", &self.key).finish_non_exhaustive()
    }
}
