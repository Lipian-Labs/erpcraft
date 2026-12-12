// SPDX-License-Identifier: AGPL-3.0-only
//! When to send a request again and how long to wait first. Only a failure that may pass is
//! retried: a connection that could not be made, `503 Service Unavailable` and `429 Too Many
//! Requests`. The wait doubles from a base up to a ceiling, or is what the server's `Retry-After`
//! asks when it gives seconds and asks no more than the client is willing to wait. Every write
//! repeats its idempotency key, so a retry never applies a change twice while the server keeps
//! the key; so no retry starts once the call's tries have run past a deadline
//! ([`RetryPolicy::max_elapsed`], ten minutes by default), well inside the server's key lifetime
//! (at least an hour). Integer milliseconds throughout: no floating point.

use std::time::Duration;

/// `503 Service Unavailable`: the server cannot reach what it needs right now.
const SERVICE_UNAVAILABLE: u16 = 503;
/// `429 Too Many Requests`: the rate limit; `Retry-After` says when.
const TOO_MANY_REQUESTS: u16 = 429;
/// Milliseconds in a second.
const MILLIS_PER_SECOND: u64 = 1_000;

/// The default deadline for all tries of one call: ten minutes, well inside the server's
/// idempotency key lifetime, which is never less than an hour (erpcraft-server's
/// `MIN_IDEMPOTENCY_LIFETIME`).
pub const DEFAULT_MAX_ELAPSED: Duration = Duration::from_secs(600);

/// How a client retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Retries after the first try; 0 never retries.
    pub max_retries: u32,
    /// The wait before the first retry; each later one doubles it.
    pub base_delay: Duration,
    /// The longest wait the doubling reaches.
    pub max_delay: Duration,
    /// The longest `Retry-After` honoured; a server asking more is not retried, and the error
    /// reaches the caller.
    pub max_retry_after: Duration,
    /// The deadline for all tries of one call, from the moment its first try began: a retry is
    /// sent only if the time taken so far plus the wait before it is at most this, and otherwise
    /// the last failure reaches the caller. It bounds when a retry may start, not how long a try
    /// lasts.
    pub max_elapsed: Duration,
}

impl RetryPolicy {
    /// Never retries.
    pub const NONE: Self = Self {
        max_retries: 0,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
        max_retry_after: Duration::ZERO,
        max_elapsed: Duration::ZERO,
    };
}

impl Default for RetryPolicy {
    /// Three retries, waiting 200 ms, 400 ms and 800 ms (at most 5 s each), a `Retry-After`
    /// of up to 30 s, and no retry starting more than [`DEFAULT_MAX_ELAPSED`] (ten minutes)
    /// after the call's first try began.
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_millis(200),
            max_delay: Duration::from_secs(5),
            max_retry_after: Duration::from_secs(30),
            max_elapsed: DEFAULT_MAX_ELAPSED,
        }
    }
}

/// What came back from one try, as far as retrying cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome<'h> {
    /// No connection could be made.
    ConnectFailed,
    /// An answer with this status and, maybe, a `Retry-After` header.
    Answered { status: u16, retry_after: Option<&'h str> },
}

/// How long to wait before retry number `retry` (0 for the first) after `outcome`, or `None`
/// when the call must not be retried.
pub(crate) fn next_delay(
    policy: &RetryPolicy,
    retry: u32,
    outcome: Outcome<'_>,
) -> Option<Duration> {
    if retry >= policy.max_retries {
        return None;
    }
    match outcome {
        Outcome::ConnectFailed => Some(backoff(policy, retry)),
        Outcome::Answered { status, retry_after } => {
            if status != SERVICE_UNAVAILABLE && status != TOO_MANY_REQUESTS {
                return None;
            }
            match retry_after.and_then(parse_retry_after) {
                Some(asked) if asked > policy.max_retry_after => None,
                Some(asked) => Some(asked),
                None => Some(backoff(policy, retry)),
            }
        }
    }
}

/// How long to wait before retry number `retry` (0 for the first) after `outcome`, when the
/// call's tries have taken `elapsed` since the first began: [`next_delay`]'s wait, or `None` when
/// the call must not be retried, either by [`next_delay`] or because the retry would start after
/// [`RetryPolicy::max_elapsed`] (`elapsed` plus the wait above it).
pub(crate) fn next_retry(
    policy: &RetryPolicy,
    (retry, elapsed): (u32, Duration),
    outcome: Outcome<'_>,
) -> Option<Duration> {
    let delay = next_delay(policy, retry, outcome)?;
    let starts = elapsed.checked_add(delay)?;
    (starts <= policy.max_elapsed).then_some(delay)
}

/// Whether a retry may still be sent once its wait is over, when the call's tries have then taken
/// `elapsed` (`None`: the time cannot be measured): only if that is at most
/// [`RetryPolicy::max_elapsed`]. [`next_retry`] judged the retry by the wait it asked for; a
/// timer that fires late, or a host that was asleep, can still carry the retry past the
/// deadline, and then the outcome before the wait reaches the caller instead.
pub(crate) fn may_send_after_wait(policy: &RetryPolicy, elapsed: Option<Duration>) -> bool {
    elapsed.is_some_and(|elapsed| elapsed <= policy.max_elapsed)
}

/// The doubling wait before retry number `retry`: `base_delay * 2^retry`, at most `max_delay`.
pub(crate) fn backoff(policy: &RetryPolicy, retry: u32) -> Duration {
    let base = u64::try_from(policy.base_delay.as_millis()).unwrap_or(u64::MAX);
    let ceiling = u64::try_from(policy.max_delay.as_millis()).unwrap_or(u64::MAX);
    let factor = 1_u64.checked_shl(retry).unwrap_or(u64::MAX);
    Duration::from_millis(base.saturating_mul(factor).min(ceiling))
}

/// A `Retry-After` in seconds (`120`). The HTTP date form is not read: the client then waits its
/// own backoff, which needs no clock.
pub(crate) fn parse_retry_after(value: &str) -> Option<Duration> {
    let seconds = value.trim();
    if seconds.is_empty() || !seconds.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let seconds: u64 = seconds.parse().ok()?;
    Some(Duration::from_millis(seconds.saturating_mul(MILLIS_PER_SECOND)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answered(status: u16, retry_after: Option<&str>) -> Outcome<'_> {
        Outcome::Answered { status, retry_after }
    }

    #[test]
    fn the_wait_doubles_up_to_the_ceiling() {
        let policy = RetryPolicy::default();
        let waits: Vec<u128> = (0..7).map(|retry| backoff(&policy, retry).as_millis()).collect();
        assert_eq!(waits, [200, 400, 800, 1_600, 3_200, 5_000, 5_000]);
        assert_eq!(backoff(&policy, 200), Duration::from_secs(5));
    }

    #[test]
    fn only_connection_failures_503_and_429_are_retried() {
        let policy = RetryPolicy::default();
        let first = Some(Duration::from_millis(200));
        assert_eq!(next_delay(&policy, 0, Outcome::ConnectFailed), first);
        assert_eq!(next_delay(&policy, 0, answered(503, None)), first);
        assert_eq!(next_delay(&policy, 0, answered(429, None)), first);
        for status in [200, 400, 404, 409, 422, 500, 502] {
            assert_eq!(next_delay(&policy, 0, answered(status, None)), None, "{status}");
        }
    }

    #[test]
    fn retry_after_in_seconds_is_honoured_up_to_the_limit() {
        let policy = RetryPolicy::default();
        assert_eq!(next_delay(&policy, 0, answered(429, Some("7"))), Some(Duration::from_secs(7)));
        assert_eq!(next_delay(&policy, 0, answered(429, Some("31"))), None);
        let dated = answered(503, Some("Wed, 21 Oct 2026 07:28:00 GMT"));
        assert_eq!(next_delay(&policy, 1, dated), Some(Duration::from_millis(400)));
    }

    #[test]
    fn retries_stop_after_the_last_one() {
        let policy = RetryPolicy::default();
        assert!(next_delay(&policy, 2, Outcome::ConnectFailed).is_some());
        assert_eq!(next_delay(&policy, 3, Outcome::ConnectFailed), None);
        assert_eq!(next_delay(&RetryPolicy::NONE, 0, Outcome::ConnectFailed), None);
    }

    #[test]
    fn a_retry_starting_exactly_at_the_deadline_is_sent_and_one_later_is_not() {
        let policy = RetryPolicy::default();
        let first = Duration::from_millis(200);
        let at_deadline = DEFAULT_MAX_ELAPSED.saturating_sub(first);
        let one_later = at_deadline.saturating_add(Duration::from_millis(1));
        let one_unit_later = at_deadline.saturating_add(Duration::from_nanos(1));
        let failed = Outcome::ConnectFailed;
        assert_eq!(next_retry(&policy, (0, at_deadline), failed), Some(first));
        assert_eq!(next_retry(&policy, (0, one_later), failed), None);
        assert_eq!(next_retry(&policy, (0, one_unit_later), failed), None);
        assert_eq!(next_retry(&policy, (0, Duration::ZERO), failed), Some(first));
    }

    #[test]
    fn the_deadline_counts_a_retry_after_wait_too() {
        let policy = RetryPolicy::default();
        let asked = Duration::from_secs(30);
        let busy = answered(429, Some("30"));
        let at_deadline = DEFAULT_MAX_ELAPSED.saturating_sub(asked);
        assert_eq!(next_retry(&policy, (1, at_deadline), busy), Some(asked));
        let past = at_deadline.saturating_add(Duration::from_millis(1));
        assert_eq!(next_retry(&policy, (1, past), busy), None);
    }

    #[test]
    fn the_deadline_never_brings_back_a_retry_next_delay_refuses() {
        let policy = RetryPolicy::default();
        assert_eq!(next_retry(&policy, (3, Duration::ZERO), Outcome::ConnectFailed), None);
        assert_eq!(next_retry(&policy, (0, Duration::ZERO), answered(500, None)), None);
        let never = (0, Duration::ZERO);
        assert_eq!(next_retry(&RetryPolicy::NONE, never, Outcome::ConnectFailed), None);
        assert_eq!(next_retry(&policy, (0, Duration::MAX), Outcome::ConnectFailed), None);
    }

    #[test]
    fn after_the_wait_a_retry_is_sent_up_to_the_deadline_and_not_after() {
        let policy = RetryPolicy::default();
        let past = DEFAULT_MAX_ELAPSED.saturating_add(Duration::from_nanos(1));
        assert!(may_send_after_wait(&policy, Some(DEFAULT_MAX_ELAPSED)));
        assert!(may_send_after_wait(&policy, Some(Duration::ZERO)));
        assert!(!may_send_after_wait(&policy, Some(past)));
        assert!(!may_send_after_wait(&policy, None));
    }

    #[test]
    fn the_default_deadline_is_ten_minutes_and_none_has_none() {
        // Ten minutes, the deadline #45 chose.
        assert_eq!(RetryPolicy::default().max_elapsed, Duration::from_secs(600));
        assert_eq!(RetryPolicy::NONE.max_elapsed, Duration::ZERO);
    }

    #[test]
    fn retry_after_reads_only_whole_seconds() {
        assert_eq!(parse_retry_after(" 0 "), Some(Duration::ZERO));
        assert_eq!(parse_retry_after("120"), Some(Duration::from_secs(120)));
        for value in ["", "-1", "1.5", "soon", "99999999999999999999999"] {
            assert_eq!(parse_retry_after(value), None, "{value}");
        }
    }
}
