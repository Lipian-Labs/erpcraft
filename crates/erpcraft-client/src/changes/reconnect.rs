// SPDX-License-Identifier: AGPL-3.0-only
//! How long the feed waits before connecting again. The client's [`RetryPolicy`] gives the
//! doubling wait (`retry.rs`, integer milliseconds, capped at `max_delay`); a feed is meant to
//! stay up, so it keeps trying past `max_retries` at the capped wait, and the count of tries
//! starts again once a connection was ready. A policy that never retries
//! ([`RetryPolicy::NONE`], `max_retries` 0) never reconnects: the first drop ends the feed.

use std::time::Duration;

use crate::retry::{RetryPolicy, backoff};

/// The shortest wait between connections, so a policy with no base delay cannot spin.
pub(crate) const MIN_RECONNECT_DELAY: Duration = Duration::from_millis(100);

/// The wait before connection try number `attempt` (0 for the first after a drop), or `None`
/// when the policy never retries.
pub(crate) fn reconnect_delay(policy: &RetryPolicy, attempt: u32) -> Option<Duration> {
    if policy.max_retries == 0 {
        return None;
    }
    Some(backoff(policy, attempt).max(MIN_RECONNECT_DELAY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_to_the_ceiling_and_stays_there() {
        let policy = RetryPolicy::default();
        let waits: Vec<Option<u128>> = [0, 1, 2, 3, 5, 40]
            .iter()
            .map(|&attempt| reconnect_delay(&policy, attempt).map(|wait| wait.as_millis()))
            .collect();
        let expected = [200, 400, 800, 1_600, 5_000, 5_000].map(Some);
        assert_eq!(waits, expected);
    }

    #[test]
    fn a_policy_without_retries_never_reconnects() {
        assert_eq!(reconnect_delay(&RetryPolicy::NONE, 0), None);
    }

    #[test]
    fn a_zero_base_delay_still_waits_the_minimum() {
        let policy = RetryPolicy { base_delay: Duration::ZERO, ..RetryPolicy::default() };
        assert_eq!(reconnect_delay(&policy, 3), Some(Duration::from_millis(100)));
    }
}
