// SPDX-License-Identifier: AGPL-3.0-only
//! [`Config`], the app's timeouts and limits, and [`PoolSettings`], the database pool's.

use std::num::NonZeroU32;
use std::time::Duration;

use super::cleanup::CleanupConfig;
use super::feed::FeedConfig;
use super::limits::{RateLimits, RetryPolicy};
use super::proxies::TrustedProxies;

/// How long one request may take, from the first byte read to the response, before it is
/// answered `UNAVAILABLE` and its work dropped. Whether a write was kept is then unknown: a
/// timeout while `COMMIT`'s reply is awaited may leave it committed. The caller retries it with
/// the same idempotency key, which is safe because the change and its stored response commit
/// together (the retry replays it if it was kept, and runs it once if not).
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The largest request body accepted, in bytes (1 MiB); a larger one is `PAYLOAD_TOO_LARGE`.
pub const DEFAULT_BODY_LIMIT: usize = 1_048_576;

/// How long an idempotency key's stored response is replayed: a client retrying for longer is
/// treated as making a new request.
pub const DEFAULT_IDEMPOTENCY_LIFETIME: Duration = Duration::from_hours(24);

/// How long the readiness check waits for the database.
pub const DEFAULT_READINESS_TIMEOUT: Duration = Duration::from_secs(2);

/// Most connections the pool opens: 10. Never zero (sqlx panics on a pool of none), so the type
/// says so; `MIN` is 1.
pub const DEFAULT_MAX_CONNECTIONS: NonZeroU32 = NonZeroU32::MIN.saturating_add(9);

/// How long a request waits for a free connection before it is answered `UNAVAILABLE`.
pub const DEFAULT_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest one statement may run (Postgres's `statement_timeout`).
pub const DEFAULT_STATEMENT_TIMEOUT: Duration = Duration::from_secs(20);

/// The longest a connection may sit idle inside a transaction before Postgres ends it
/// (`idle_in_transaction_session_timeout`), so a stuck request can't hold row locks.
pub const DEFAULT_IDLE_IN_TRANSACTION_TIMEOUT: Duration = Duration::from_secs(60);

/// Connections are closed and opened again after this long, so a pool finds a new primary
/// after a failover even when its old connections still answer.
pub const DEFAULT_MAX_LIFETIME: Duration = Duration::from_mins(30);

/// An unused connection is closed after this long.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_mins(10);

/// The app's timeouts, limits and retries. `Config::default()` is what production runs; tests
/// set smaller limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// See [`DEFAULT_REQUEST_TIMEOUT`].
    pub request_timeout: Duration,
    /// See [`DEFAULT_BODY_LIMIT`].
    pub body_limit: usize,
    /// See [`DEFAULT_IDEMPOTENCY_LIFETIME`].
    pub idempotency_lifetime: Duration,
    /// See [`DEFAULT_READINESS_TIMEOUT`].
    pub readiness_timeout: Duration,
    /// Requests per minute per address and per principal.
    pub rate_limits: RateLimits,
    /// The retry of writes that lose a serialization race.
    pub retry: RetryPolicy,
    /// The change feed's timings and limits.
    pub change_feed: FeedConfig,
    /// The clean-up job's interval and batch sizes.
    pub cleanup: CleanupConfig,
    /// The reverse proxies whose `X-Forwarded-For` names the client; none by default.
    pub trusted_proxies: TrustedProxies,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            body_limit: DEFAULT_BODY_LIMIT,
            idempotency_lifetime: DEFAULT_IDEMPOTENCY_LIFETIME,
            readiness_timeout: DEFAULT_READINESS_TIMEOUT,
            rate_limits: RateLimits::default(),
            retry: RetryPolicy::default(),
            change_feed: FeedConfig::default(),
            cleanup: CleanupConfig::default(),
            trusted_proxies: TrustedProxies::default(),
        }
    }
}

/// The database pool: sizes and timeouts that let it recover by itself after a failover, and
/// the role its connections act as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolSettings {
    /// See [`DEFAULT_MAX_CONNECTIONS`].
    pub max_connections: NonZeroU32,
    /// See [`DEFAULT_ACQUIRE_TIMEOUT`].
    pub acquire_timeout: Duration,
    /// See [`DEFAULT_STATEMENT_TIMEOUT`].
    pub statement_timeout: Duration,
    /// See [`DEFAULT_IDLE_IN_TRANSACTION_TIMEOUT`].
    pub idle_in_transaction_timeout: Duration,
    /// See [`DEFAULT_MAX_LIFETIME`].
    pub max_lifetime: Duration,
    /// See [`DEFAULT_IDLE_TIMEOUT`].
    pub idle_timeout: Duration,
    /// A role every connection switches to when it opens (`erpcraft_app`), for a login role
    /// that is a member of it without inheriting it; `None` to act as the login role itself.
    pub role: Option<String>,
}

impl Default for PoolSettings {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_MAX_CONNECTIONS,
            acquire_timeout: DEFAULT_ACQUIRE_TIMEOUT,
            statement_timeout: DEFAULT_STATEMENT_TIMEOUT,
            idle_in_transaction_timeout: DEFAULT_IDLE_IN_TRANSACTION_TIMEOUT,
            max_lifetime: DEFAULT_MAX_LIFETIME,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            role: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_pool_has_ten_connections() {
        assert_eq!(PoolSettings::default().max_connections.get(), 10);
    }
}
