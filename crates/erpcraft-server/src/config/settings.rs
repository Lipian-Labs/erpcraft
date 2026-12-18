// SPDX-License-Identifier: AGPL-3.0-only
//! [`Config`], the app's timeouts and limits, and [`PoolSettings`], the database pool's.

use std::num::NonZeroU32;
use std::time::Duration;

use super::cleanup::CleanupConfig;
use super::cors::CorsConfig;
use super::feed::FeedConfig;
use super::files::FilesConfig;
use super::limits::{RateLimits, RetryPolicy};
use super::mcp::McpConfig;
use super::proxies::TrustedProxies;
use super::sign_in::SignInConfig;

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

/// The shortest idempotency key lifetime used, an hour: longer than any retry of a write (a
/// request times out after [`DEFAULT_REQUEST_TIMEOUT`]). erpcraft-db's
/// `api_claim_idempotency_key` raises a shorter lifetime to the same hour, so a shorter
/// [`Config::idempotency_lifetime`] is raised here rather than silently there.
pub const MIN_IDEMPOTENCY_LIFETIME: Duration = Duration::from_hours(1);

/// The longest idempotency key lifetime used, seven days, so no key is held for ever.
/// erpcraft-db's `api_claim_idempotency_key` lowers a longer lifetime to the same seven days.
pub const MAX_IDEMPOTENCY_LIFETIME: Duration = Duration::from_hours(168);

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
    /// See [`DEFAULT_IDEMPOTENCY_LIFETIME`]; at least [`MIN_IDEMPOTENCY_LIFETIME`] and at most
    /// [`MAX_IDEMPOTENCY_LIFETIME`] are used ([`Config::effective_idempotency_lifetime`]).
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
    /// Where attachments' content is stored, and the largest upload; no store by default
    /// (attachments off).
    pub files: FilesConfig,
    /// Whether agents are served at `/mcp`; off by default.
    pub mcp: McpConfig,
    /// This server's own address and its secrets folder, for tenants that sign in through a
    /// provider; neither is set by default.
    pub sign_in: SignInConfig,
    /// The browser origins whose pages may call the API from another origin; none by default
    /// (CORS off).
    pub cors: CorsConfig,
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
            files: FilesConfig::default(),
            mcp: McpConfig::default(),
            sign_in: SignInConfig::default(),
            cors: CorsConfig::default(),
        }
    }
}

impl Config {
    /// The idempotency key lifetime the server uses: [`Config::idempotency_lifetime`], raised
    /// to [`MIN_IDEMPOTENCY_LIFETIME`] or lowered to [`MAX_IDEMPOTENCY_LIFETIME`], as the
    /// database's claim function would.
    #[must_use]
    pub fn effective_idempotency_lifetime(&self) -> Duration {
        self.idempotency_lifetime.clamp(MIN_IDEMPOTENCY_LIFETIME, MAX_IDEMPOTENCY_LIFETIME)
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

    #[test]
    fn an_idempotency_lifetime_is_kept_between_an_hour_and_seven_days() {
        let with = |idempotency_lifetime| Config { idempotency_lifetime, ..Config::default() };
        let hour = Duration::from_secs(3600);
        let week = Duration::from_secs(604_800);
        assert_eq!((MIN_IDEMPOTENCY_LIFETIME, MAX_IDEMPOTENCY_LIFETIME), (hour, week));
        assert_eq!(with(Duration::ZERO).effective_idempotency_lifetime(), hour);
        assert_eq!(with(Duration::from_secs(3599)).effective_idempotency_lifetime(), hour);
        let day = Duration::from_secs(86_400);
        assert_eq!(Config::default().effective_idempotency_lifetime(), day);
        assert_eq!(with(week).effective_idempotency_lifetime(), week);
        assert_eq!(with(Duration::from_secs(604_801)).effective_idempotency_lifetime(), week);
    }

    #[test]
    fn the_database_claim_keeps_a_lifetime_between_the_same_bounds() {
        let migration = include_str!(
            "../../../erpcraft-db/migrations/20261219090000_api_idempotency_key_functions.sql"
        );
        let min = MIN_IDEMPOTENCY_LIFETIME.as_secs();
        let max = MAX_IDEMPOTENCY_LIFETIME.as_secs();
        let clamp = format!("least(greatest(lifetime_secs, {min}), {max})");
        assert!(migration.contains(&clamp), "the migration does not clamp to {min}..={max} s");
    }
}
