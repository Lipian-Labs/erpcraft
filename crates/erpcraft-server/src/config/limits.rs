// SPDX-License-Identifier: AGPL-3.0-only
//! The API's rate limits and the retry of serialization failures.

use std::time::Duration;

/// Requests a minute one client address may make to the routes that need no credentials (the
/// sign-in routes), and with credentials that are refused.
pub const UNAUTHENTICATED_PER_MINUTE: u32 = 60;

/// Requests a minute one signed-in principal (a tenant's user) may make.
pub const AUTHENTICATED_PER_MINUTE: u32 = 600;

/// Writes (`POST`, `PUT`, `PATCH`, `DELETE`) a minute one principal may make; they count towards
/// [`AUTHENTICATED_PER_MINUTE`] too.
pub const WRITES_PER_MINUTE: u32 = 30;

/// Attempts at one write, the first included, before a serialization failure is given up on.
pub const WRITE_ATTEMPTS: u32 = 5;

/// The wait before the first retry, in milliseconds; each later wait doubles it.
pub const FIRST_RETRY_DELAY_MS: u64 = 10;

/// The longest wait between two attempts, in milliseconds.
pub const MAX_RETRY_DELAY_MS: u64 = 160;

/// Requests allowed per fixed one-minute window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimits {
    /// Per client address, without valid credentials.
    pub unauthenticated_per_minute: u32,
    /// Per principal, every request.
    pub authenticated_per_minute: u32,
    /// Per principal, writes only.
    pub writes_per_minute: u32,
}

impl Default for RateLimits {
    fn default() -> Self {
        Self {
            unauthenticated_per_minute: UNAUTHENTICATED_PER_MINUTE,
            authenticated_per_minute: AUTHENTICATED_PER_MINUTE,
            writes_per_minute: WRITES_PER_MINUTE,
        }
    }
}

/// How a write that lost a serialization race is retried: a bounded number of attempts with a
/// doubling wait, capped, plus up to as much again of random jitter so racing writers part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Attempts in all, the first included; at least one is always made.
    pub attempts: u32,
    /// The wait before the first retry, in milliseconds.
    pub first_delay_ms: u64,
    /// The longest wait, in milliseconds, before jitter.
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: WRITE_ATTEMPTS,
            first_delay_ms: FIRST_RETRY_DELAY_MS,
            max_delay_ms: MAX_RETRY_DELAY_MS,
        }
    }
}

impl RetryPolicy {
    /// The wait before retry number `retry` (0 for the first retry), without jitter, or `None`
    /// when every attempt has been made.
    pub fn base_delay(&self, retry: u32) -> Option<Duration> {
        let next_attempt = retry.checked_add(2)?;
        if next_attempt > self.attempts {
            return None;
        }
        let factor = 1_u64.checked_shl(retry).unwrap_or(u64::MAX);
        let delay = self.first_delay_ms.saturating_mul(factor).min(self.max_delay_ms);
        Some(Duration::from_millis(delay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_double_up_to_the_cap_and_stop_after_the_last_attempt() {
        let policy = RetryPolicy::default();
        let delays: Vec<Option<u128>> =
            (0..5).map(|retry| policy.base_delay(retry).map(|delay| delay.as_millis())).collect();
        // Five attempts: four retries waiting 10, 20, 40 and 80 ms, then none.
        assert_eq!(delays, [Some(10), Some(20), Some(40), Some(80), None]);
    }

    #[test]
    fn the_cap_holds_and_huge_retry_numbers_do_not_overflow() {
        let policy = RetryPolicy { attempts: u32::MAX, first_delay_ms: 10, max_delay_ms: 160 };
        assert_eq!(policy.base_delay(10), Some(Duration::from_millis(160)));
        assert_eq!(policy.base_delay(200), Some(Duration::from_millis(160)));
        assert_eq!(policy.base_delay(u32::MAX), None);
    }

    #[test]
    fn one_attempt_means_no_retry() {
        let policy = RetryPolicy { attempts: 1, ..RetryPolicy::default() };
        assert_eq!(policy.base_delay(0), None);
    }

    #[test]
    fn the_defaults_are_the_api_rules() {
        let limits = RateLimits::default();
        assert_eq!(
            (
                limits.unauthenticated_per_minute,
                limits.authenticated_per_minute,
                limits.writes_per_minute
            ),
            (60, 600, 30)
        );
    }
}
