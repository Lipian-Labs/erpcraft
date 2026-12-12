// SPDX-License-Identifier: AGPL-3.0-only
//! What the caller's handles ask the feed's driver, kept as state rather than as a queue of
//! messages, so it stays bounded however often the caller subscribes and drops while the
//! driver is not reading (during a reconnect, or before it runs):
//!
//! - a subscription asked for and not yet taken by the driver holds one of the feed's
//!   [`erpcraft_api::MAX_SUBSCRIPTIONS`] places, so at most that many wait; one dropped before
//!   the driver took it is simply taken back out (nothing to unsubscribe);
//! - a dropped or resumed subscription the driver already took is a key in a set, at most one
//!   entry per subscription; dropping never waits and is never lost (`Drop` cannot await).
//!
//! Once the driver stops, the queue is closed: waiting subscriptions are handed back to it to
//! end with its error, and nothing new is taken.

use std::collections::BTreeSet;
use std::mem;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use erpcraft_api::{FeedCursor, Target};

use super::slot::Outlet;

/// A subscription's own number on the feed, for its whole life (the number the server knows
/// changes with every connection and every pause).
pub(crate) type Key = u64;

/// A subscription asked for.
#[derive(Debug)]
pub(crate) struct Request {
    /// The subscription's number.
    pub(crate) key: Key,
    /// What to watch.
    pub(crate) target: Target,
    /// Where to resume from; `None` from now.
    pub(crate) after: Option<FeedCursor>,
    /// Where its events go.
    pub(crate) outlet: Outlet,
}

/// Everything asked since the driver last looked, in the order to apply it.
#[derive(Debug, Default)]
pub(crate) struct Batch {
    /// New subscriptions.
    pub(crate) subscribes: Vec<Request>,
    /// Subscriptions dropped by the caller.
    pub(crate) dropped: Vec<Key>,
    /// Subscriptions whose reader emptied a buffer that had filled.
    pub(crate) resumes: Vec<Key>,
}

#[derive(Debug, Default)]
struct State {
    subscribes: Vec<Request>,
    dropped: BTreeSet<Key>,
    resumes: BTreeSet<Key>,
    waker: Option<Waker>,
    closed: bool,
}

/// The requests between the handles and the driver.
#[derive(Debug, Default)]
pub(crate) struct Commands {
    state: Mutex<State>,
}

impl Commands {
    /// The state; every change is one push, removal or flag, so a panic elsewhere while it was
    /// held leaves it whole.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks for `request`; gives it back once the driver has stopped.
    pub(crate) fn subscribe(&self, request: Request) -> Result<(), Request> {
        let mut state = self.lock();
        if state.closed {
            return Err(request);
        }
        state.subscribes.push(request);
        wake(state);
        Ok(())
    }

    /// Subscription `key` was dropped: taken back out if still waiting, else unsubscribed.
    pub(crate) fn drop_subscription(&self, key: Key) {
        let mut state = self.lock();
        state.resumes.remove(&key);
        let waiting = state.subscribes.iter().position(|request| request.key == key);
        let taken_back = waiting.map(|index| state.subscribes.swap_remove(index));
        if taken_back.is_none() && !state.closed {
            state.dropped.insert(key);
        }
        wake(state);
        // The taken-back request's outlet ends its (gone) subscription as it drops here.
        drop(taken_back);
    }

    /// Asks to resume subscription `key`; `false` once the driver has stopped.
    pub(crate) fn resume(&self, key: Key) -> bool {
        let mut state = self.lock();
        if state.closed {
            return false;
        }
        state.resumes.insert(key);
        wake(state);
        true
    }

    /// Everything asked so far, or `Pending` with the driver's waker kept.
    pub(crate) fn poll_take(&self, context: &Context<'_>) -> Poll<Batch> {
        let mut state = self.lock();
        if state.subscribes.is_empty() && state.dropped.is_empty() && state.resumes.is_empty() {
            state.waker = Some(context.waker().clone());
            return Poll::Pending;
        }
        Poll::Ready(Batch {
            subscribes: mem::take(&mut state.subscribes),
            dropped: mem::take(&mut state.dropped).into_iter().collect(),
            resumes: mem::take(&mut state.resumes).into_iter().collect(),
        })
    }

    /// The driver stopped: nothing more is taken, and the subscriptions still waiting are
    /// handed back to be ended.
    pub(crate) fn close(&self) -> Vec<Outlet> {
        let mut state = self.lock();
        state.closed = true;
        state.dropped.clear();
        state.resumes.clear();
        state.waker = None;
        mem::take(&mut state.subscribes).into_iter().map(|request| request.outlet).collect()
    }

    /// How many entries wait, in all (read by the tests).
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        let state = self.lock();
        let sets = state.dropped.len().saturating_add(state.resumes.len());
        state.subscribes.len().saturating_add(sets)
    }
}

/// Wakes the driver, if it waits, after letting go of the state.
fn wake(mut state: MutexGuard<'_, State>) {
    let waker = state.waker.take();
    drop(state);
    if let Some(waker) = waker {
        waker.wake();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::changes::slot::Slot;

    fn request(key: Key) -> Request {
        let target = Target::RecordType { path: "companies".to_owned() };
        Request { key, target, after: None, outlet: Outlet::new(Arc::new(Slot::default())) }
    }

    fn take(commands: &Commands) -> Poll<Batch> {
        commands.poll_take(&Context::from_waker(Waker::noop()))
    }

    #[test]
    fn subscribing_and_dropping_while_the_driver_is_away_leaves_nothing_behind() {
        let commands = Commands::default();
        for key in 0..10_000 {
            commands.subscribe(request(key)).unwrap();
            commands.drop_subscription(key);
        }
        assert_eq!(commands.waiting(), 0);
        assert!(take(&commands).is_pending());
    }

    #[test]
    fn a_taken_subscription_dropped_is_unsubscribed_once() {
        let commands = Commands::default();
        commands.subscribe(request(4)).unwrap();
        let Poll::Ready(first) = take(&commands) else { panic!("the subscribe") };
        assert_eq!(first.subscribes.len(), 1);
        assert!(commands.resume(4));
        commands.drop_subscription(4);
        commands.drop_subscription(4);
        let Poll::Ready(second) = take(&commands) else { panic!("the drop") };
        assert!(second.subscribes.is_empty() && second.resumes.is_empty());
        assert_eq!(second.dropped, [4]);
    }

    #[test]
    fn a_closed_queue_hands_back_what_waited_and_takes_nothing_more() {
        let commands = Commands::default();
        commands.subscribe(request(1)).unwrap();
        commands.subscribe(request(2)).unwrap();
        assert_eq!(commands.close().len(), 2);
        assert!(commands.subscribe(request(3)).is_err());
        assert!(!commands.resume(1));
        commands.drop_subscription(1);
        assert_eq!(commands.waiting(), 0);
    }
}
