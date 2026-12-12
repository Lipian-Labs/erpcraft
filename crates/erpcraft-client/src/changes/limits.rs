// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed's limits: the largest frame read and how long opening a connection may
//! take, the events a subscription buffers for a caller who is not reading, and the
//! subscriptions one feed holds.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use erpcraft_api::MAX_SUBSCRIPTIONS;

use crate::error::ClientError;

/// How a connection is made.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ConnectSettings {
    /// The largest frame read, in bytes.
    pub(crate) frame_limit: usize,
    /// How long opening the connection (TCP, TLS and the upgrade) may take.
    pub(crate) timeout: Duration,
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
    live.fetch_update(Ordering::AcqRel, Ordering::Acquire, |taken| {
        taken.checked_add(1).filter(|&taken| taken <= MAX_SUBSCRIPTIONS)
    })
    .map(|_| ())
    .map_err(|_| ClientError::TooManySubscriptions { limit: MAX_SUBSCRIPTIONS })
}

/// Gives back a place taken by [`take_place`].
pub(crate) fn give_back_place(live: &AtomicUsize) {
    // An `Err` means the count was already zero, which a place taken first never leaves.
    let _ = live.fetch_update(Ordering::AcqRel, Ordering::Acquire, |taken| taken.checked_sub(1));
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
    fn giving_back_more_than_was_taken_stays_at_zero() {
        let live = AtomicUsize::new(0);
        give_back_place(&live);
        assert_eq!(live.load(Ordering::Acquire), 0);
    }
}
