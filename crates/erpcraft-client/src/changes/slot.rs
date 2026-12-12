// SPDX-License-Identifier: AGPL-3.0-only
//! One subscription's buffer between the feed's driver, which delivers into it, and the
//! [`crate::Subscription`] the caller reads. It holds at most [`SUBSCRIPTION_BUFFER`] events.
//! When it is full the delivery is refused and the slot remembers it was paused; the driver
//! then unsubscribes on the server and keeps the cursor of the last event delivered. When the
//! caller has read everything, the read that finds the buffer empty asks the driver to resume,
//! which subscribes again after that cursor: the server sends what was missed (or a reset), so
//! nothing is lost and a slow reader holds up no other subscription. One lock covers the
//! buffer, the pause and the end, so a pause is never missed between a delivery and a read.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use super::feed::FeedEvent;
use super::limits::SUBSCRIPTION_BUFFER;
use crate::error::ClientError;

/// What a read of the slot gives.
pub(crate) type Item = Option<Result<FeedEvent, ClientError>>;

/// The buffer, shared by the driver's [`Outlet`] and the caller's subscription.
#[derive(Debug, Default)]
pub(crate) struct Slot {
    state: Mutex<SlotState>,
}

#[derive(Debug, Default)]
struct SlotState {
    queue: VecDeque<FeedEvent>,
    waker: Option<Waker>,
    paused: bool,
    end: End,
}

/// Whether the subscription goes on.
#[derive(Debug, Default)]
enum End {
    /// Events may still come.
    #[default]
    Open,
    /// No more events: after the buffered ones, the error (if any), then the end.
    Ending(Option<ClientError>),
    /// Everything was read.
    Done,
}

/// What a read found.
pub(crate) struct Read {
    /// What to give the caller.
    pub(crate) poll: Poll<Item>,
    /// Whether the driver must resume the subscription.
    pub(crate) resume: bool,
}

impl Slot {
    /// The state; a panic elsewhere while it was held leaves it whole (every change is one
    /// push, pop or flag).
    fn lock(&self) -> MutexGuard<'_, SlotState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Buffers `event`; `false` (and paused) when the buffer is full. An ended slot takes and
    /// drops it: its reader is gone or done.
    fn deliver(&self, event: FeedEvent) -> bool {
        let mut state = self.lock();
        if !matches!(state.end, End::Open) {
            return true;
        }
        if state.queue.len() >= SUBSCRIPTION_BUFFER {
            state.paused = true;
            return false;
        }
        state.queue.push_back(event);
        wake(&mut state);
        true
    }

    /// Ends the subscription with `error` after the buffered events, unless it already ended.
    fn end(&self, error: Option<ClientError>) {
        let mut state = self.lock();
        if matches!(state.end, End::Open) {
            state.end = End::Ending(error);
            wake(&mut state);
        }
    }

    /// The next event, the end, or `Pending` with the waker kept.
    pub(crate) fn read(&self, context: &Context<'_>) -> Read {
        let mut state = self.lock();
        if let Some(event) = state.queue.pop_front() {
            return Read { poll: Poll::Ready(Some(Ok(event))), resume: false };
        }
        match std::mem::replace(&mut state.end, End::Done) {
            End::Ending(error) => {
                return Read { poll: Poll::Ready(error.map(Err)), resume: false };
            }
            End::Done => return Read { poll: Poll::Ready(None), resume: false },
            End::Open => state.end = End::Open,
        }
        let resume = std::mem::replace(&mut state.paused, false);
        state.waker = Some(context.waker().clone());
        Read { poll: Poll::Pending, resume }
    }
}

/// Wakes the reader, if one waits.
fn wake(state: &mut SlotState) {
    if let Some(waker) = state.waker.take() {
        waker.wake();
    }
}

/// The driver's side of a slot. Dropped without [`Outlet::end`] (the driver stopped, or the
/// subscribe command was never handled), it ends the subscription, so no reader waits forever.
#[derive(Debug)]
pub(crate) struct Outlet {
    slot: Arc<Slot>,
}

impl Outlet {
    /// The driver's side of `slot`.
    pub(crate) fn new(slot: Arc<Slot>) -> Self {
        Self { slot }
    }

    /// Buffers `event`; `false` when the buffer is full and the subscription must pause.
    pub(crate) fn deliver(&self, event: FeedEvent) -> bool {
        self.slot.deliver(event)
    }

    /// Ends the subscription with `error` after its buffered events.
    pub(crate) fn end(self, error: Option<ClientError>) {
        self.slot.end(error);
    }
}

impl Drop for Outlet {
    fn drop(&mut self) {
        self.slot.end(None);
    }
}

#[cfg(test)]
mod tests {
    use std::task::Waker;

    use erpcraft_api::{ApiError, ErrorCode};

    use super::*;

    fn read(slot: &Slot) -> Read {
        slot.read(&Context::from_waker(Waker::noop()))
    }

    #[test]
    fn events_come_out_in_order_then_the_error_then_the_end() {
        let slot = Arc::new(Slot::default());
        let outlet = Outlet::new(Arc::clone(&slot));
        assert!(outlet.deliver(FeedEvent::Reset));
        let error = ApiError::new(ErrorCode::NotFound, "No such record type.");
        outlet.end(Some(ClientError::FeedRefused { error, cursor: None }));
        assert!(matches!(read(&slot).poll, Poll::Ready(Some(Ok(FeedEvent::Reset)))));
        let Poll::Ready(Some(Err(refused))) = read(&slot).poll else { panic!("the error") };
        assert_eq!(refused.code(), Some(ErrorCode::NotFound));
        assert!(matches!(read(&slot).poll, Poll::Ready(None)));
        assert!(matches!(read(&slot).poll, Poll::Ready(None)));
    }

    #[test]
    fn a_full_buffer_pauses_and_the_read_that_empties_it_resumes() {
        let slot = Arc::new(Slot::default());
        let outlet = Outlet::new(Arc::clone(&slot));
        for _ in 0..256 {
            assert!(outlet.deliver(FeedEvent::Reset));
        }
        assert!(!outlet.deliver(FeedEvent::Reset), "the 257th event is refused");
        for _ in 0..256 {
            let next = read(&slot);
            assert!(matches!(next.poll, Poll::Ready(Some(Ok(_)))) && !next.resume);
        }
        let empty = read(&slot);
        assert!(empty.poll.is_pending() && empty.resume);
        assert!(!read(&slot).resume, "resumed once");
    }

    #[test]
    fn a_dropped_outlet_ends_the_subscription() {
        let slot = Arc::new(Slot::default());
        assert!(read(&slot).poll.is_pending());
        drop(Outlet::new(Arc::clone(&slot)));
        assert!(matches!(read(&slot).poll, Poll::Ready(None)));
    }
}
