// SPDX-License-Identifier: AGPL-3.0-only
//! What the caller's handles ask the feed's driver: the feed adds subscriptions, a
//! subscription removes itself when dropped and asks to resume once it has read a full buffer.

use erpcraft_api::Target;

use super::slot::Outlet;

/// A subscription's own number on the feed, for its whole life (the number the server knows
/// changes with every connection and every pause).
pub(crate) type Key = u64;

/// One request to the driver.
#[derive(Debug)]
pub(crate) enum Command {
    /// Start watching `target`, delivering into `outlet`.
    Subscribe {
        /// The subscription's number.
        key: Key,
        /// What to watch.
        target: Target,
        /// Where its events go.
        outlet: Outlet,
    },
    /// The subscription was dropped.
    Unsubscribe(Key),
    /// The subscription's reader emptied a buffer that had filled: subscribe again after its
    /// last cursor.
    Resume(Key),
}
