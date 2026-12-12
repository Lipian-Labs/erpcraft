// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed's limits: the largest frame read and sent and how long opening a connection
//! or writing to it may take, the events a subscription buffers for a caller who is not
//! reading, what a browser keeps waiting for the driver, and the subscriptions one feed holds.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use erpcraft_api::MAX_SUBSCRIPTIONS;

use crate::error::ClientError;

/// How a connection is made.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConnectSettings {
    /// The largest frame read, in bytes.
    pub(crate) frame_limit: usize,
    /// How long opening the connection (TCP, TLS and the upgrade), or writing the frames
    /// queued at one time, may take.
    pub(crate) timeout: Duration,
}

/// The largest frame the server reads by default (`DEFAULT_MAX_FRAME_BYTES` in
/// erpcraft-server's `config/feed.rs`): a subscription whose frame is larger is refused here,
/// since the server would close the connection over it. A server configured lower may still
/// refuse a smaller one.
pub(crate) const SERVER_FRAME_LIMIT: usize = 16_384;

/// The bytes a browser keeps waiting for the driver (frames received, not yet read) before the
/// feed drops the connection and resumes from its cursors: 4 MiB.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) const BROWSER_QUEUE_BYTES: usize = 4_194_304;

/// What one waiting frame counts for beyond its text, so many small frames are bounded too.
#[cfg(any(target_arch = "wasm32", test))]
const QUEUED_FRAME_OVERHEAD: usize = 64;

/// What `text_length` bytes of frame count for in a queue budget.
#[cfg(any(target_arch = "wasm32", test))]
fn queued_cost(text_length: usize) -> usize {
    text_length.saturating_add(QUEUED_FRAME_OVERHEAD)
}

/// Counts a frame of `text_length` bytes into `queued`; `false` (and nothing counted) when it
/// would pass [`BROWSER_QUEUE_BYTES`].
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn charge_queue(queued: &AtomicUsize, text_length: usize) -> bool {
    let cost = queued_cost(text_length);
    queued
        .try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
            held.checked_add(cost).filter(|&held| held <= BROWSER_QUEUE_BYTES)
        })
        .is_ok()
}

/// Takes a frame of `text_length` bytes, read by the driver, back out of `queued`.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn refund_queue(queued: &AtomicUsize, text_length: usize) {
    let cost = queued_cost(text_length);
    // An `Err` cannot happen: saturating at zero always gives a value.
    let _ = queued.try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
        Some(held.saturating_sub(cost))
    });
}

/// The largest frame the feed reads whatever the client's body limit: 1 MiB, far above any
/// event (an event names one record and its changed fields).
pub(crate) const MAX_FRAME_CEILING: usize = 1_048_576;

/// The events one subscription buffers before the feed pauses it (and resumes it from its
/// cursor once the caller has read them all).
pub(crate) const SUBSCRIPTION_BUFFER: usize = 256;

/// The largest frame read: the client's body limit, at most [`MAX_FRAME_CEILING`].
pub(crate) fn frame_limit(max_body: usize) -> usize {
    max_body.min(MAX_FRAME_CEILING)
}

/// Takes one of the feed's [`MAX_SUBSCRIPTIONS`] places in `live`.
///
/// # Errors
/// [`ClientError::TooManySubscriptions`] when all are taken.
pub(crate) fn take_place(live: &AtomicUsize) -> Result<(), ClientError> {
    live.try_update(Ordering::AcqRel, Ordering::Acquire, |taken| {
        taken.checked_add(1).filter(|&taken| taken <= MAX_SUBSCRIPTIONS)
    })
    .map(|_| ())
    .map_err(|_| ClientError::TooManySubscriptions { limit: MAX_SUBSCRIPTIONS })
}

/// Gives back a place taken by [`take_place`].
pub(crate) fn give_back_place(live: &AtomicUsize) {
    // An `Err` means the count was already zero, which a place taken first never leaves.
    let _ = live.try_update(Ordering::AcqRel, Ordering::Acquire, |taken| taken.checked_sub(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_limit_is_the_body_limit_up_to_one_mebibyte() {
        assert_eq!(frame_limit(4_096), 4_096);
        assert_eq!(frame_limit(crate::DEFAULT_MAX_BODY), 1_048_576);
        assert_eq!(frame_limit(usize::MAX), 1_048_576);
    }

    #[test]
    fn the_sixty_fifth_place_is_refused_until_one_is_given_back() {
        let live = AtomicUsize::new(0);
        for _ in 0..64 {
            take_place(&live).unwrap();
        }
        let refused = take_place(&live);
        assert!(matches!(refused, Err(ClientError::TooManySubscriptions { limit: 64 })));
        give_back_place(&live);
        assert!(take_place(&live).is_ok());
        assert_eq!(live.load(Ordering::Acquire), 64);
    }

    #[test]
    fn the_browser_queue_takes_frames_up_to_its_budget_and_counts_their_overhead() {
        let queued = AtomicUsize::new(0);
        // 4,194,304 bytes: 4,096 frames of 960 bytes, each counted as 1,024.
        for _ in 0..4_096 {
            assert!(charge_queue(&queued, 960));
        }
        assert_eq!(queued.load(Ordering::Acquire), 4_194_304);
        assert!(!charge_queue(&queued, 0), "even an empty frame costs its overhead");
        refund_queue(&queued, 960);
        assert_eq!(queued.load(Ordering::Acquire), 4_193_280);
        assert!(charge_queue(&queued, 960));
        assert!(!charge_queue(&AtomicUsize::new(0), usize::MAX));
    }

    #[test]
    fn giving_back_more_than_was_taken_stays_at_zero() {
        let live = AtomicUsize::new(0);
        give_back_place(&live);
        assert_eq!(live.load(Ordering::Acquire), 0);
    }
}
