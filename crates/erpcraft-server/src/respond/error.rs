// SPDX-License-Identifier: AGPL-3.0-only
//! [`ServerError`]: every way a request can fail, with its cause kept for the log. What the
//! client sees is decided in one place, `super::map::api_error`.

use erpcraft_auth::AuthError;
use erpcraft_auth::clock::Timestamp;
use erpcraft_records::RecordError;
use thiserror::Error;

use crate::db::is_serialization_failure;

/// Microseconds in a second, for turning a sign-in lock's end into `Retry-After` seconds.
const MICROS_PER_SECOND: i64 = 1_000_000;

/// Why a request failed. The `Display` texts are for the log only.
#[derive(Debug, Error)]
pub(crate) enum ServerError {
    /// The record store refused or failed.
    #[error("the record store failed")]
    Records(#[source] RecordError),
    /// The sign-in service refused or failed.
    #[error("the sign-in service failed")]
    Auth(#[source] AuthError),
    /// A query of the server's own failed (tenants, idempotency keys, rate limits, readiness).
    #[error("a database query failed")]
    Database(#[source] sqlx::Error),
    /// No credentials, no tenant, or credentials or a tenant that are not known.
    #[error("no valid credentials")]
    Unauthenticated,
    /// The request could not be read; the text says which part, safely.
    #[error("bad request: {0}")]
    BadRequest(&'static str),
    /// The body is over the limit.
    #[error("the body is too large")]
    PayloadTooLarge,
    /// No route has this path.
    #[error("no such route")]
    NotFound,
    /// The route has no handler for this method.
    #[error("method not allowed")]
    MethodNotAllowed,
    /// A write came without a usable idempotency key.
    #[error("missing or malformed idempotency key")]
    IdempotencyKeyRequired,
    /// The idempotency key was used before for another request.
    #[error("idempotency key used for another request")]
    IdempotencyKeyReused,
    /// Over a rate limit, or a sign-in lock.
    #[error("rate limited for {retry_after_secs} s")]
    RateLimited {
        /// Seconds until a new attempt may pass.
        retry_after_secs: u64,
    },
    /// The request took longer than the request timeout.
    #[error("the request timed out")]
    Timeout,
    /// Every attempt at a write lost a serialization race.
    #[error("every attempt lost a serialization race")]
    Busy(#[source] Box<ServerError>),
    /// The database is reachable but not ready for this binary.
    #[error("not ready: {0}")]
    NotReady(&'static str),
    /// The readiness check's query failed, whatever the reason: not ready.
    #[error("the readiness check failed")]
    ReadinessFailed(#[source] sqlx::Error),
    /// Something that should not happen; the text says what, for the log.
    #[error("internal error: {0}")]
    Internal(&'static str),
}

impl ServerError {
    /// The sign-in service's error, with a lock's end turned into seconds from `now`.
    pub(crate) fn from_auth(error: AuthError, now: Timestamp) -> Self {
        match error {
            AuthError::AccountLocked { retry_at } | AuthError::RateLimited { retry_at } => {
                Self::RateLimited { retry_after_secs: seconds_until(retry_at, now) }
            }
            other => Self::Auth(other),
        }
    }

    /// `true` if the whole transaction may be run again: Postgres refused it as a serialization
    /// failure or a deadlock (SQLSTATE 40001 or 40P01).
    pub(crate) fn is_serialization_failure(&self) -> bool {
        match self {
            Self::Records(error) => error.is_serialization_failure(),
            Self::Database(error) => is_serialization_failure(error),
            _ => false,
        }
    }

    /// Seconds to send in `Retry-After`, for an error that has them.
    pub(crate) fn retry_after_secs(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_secs } => Some(*retry_after_secs),
            _ => None,
        }
    }
}

/// Whole seconds from `now` to `until`, rounded up, and at least one.
fn seconds_until(until: Timestamp, now: Timestamp) -> u64 {
    let micros = until.unix_micros().saturating_sub(now.unix_micros());
    let whole = micros.checked_div(MICROS_PER_SECOND).unwrap_or(0);
    let part = micros.checked_rem(MICROS_PER_SECOND).unwrap_or(0);
    let rounded = if part > 0 { whole.saturating_add(1) } else { whole };
    u64::try_from(rounded).unwrap_or(0).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_until_rounds_up_and_never_says_zero() {
        let now = Timestamp::from_unix_micros(10_000_000);
        // 2.5 s ahead is 3 s; exactly 2 s is 2 s; the past and now are 1 s.
        assert_eq!(seconds_until(Timestamp::from_unix_micros(12_500_000), now), 3);
        assert_eq!(seconds_until(Timestamp::from_unix_micros(12_000_000), now), 2);
        assert_eq!(seconds_until(Timestamp::from_unix_micros(9_000_000), now), 1);
        assert_eq!(seconds_until(now, now), 1);
    }

    #[test]
    fn a_sign_in_lock_becomes_a_rate_limit_with_its_seconds() {
        let now = Timestamp::from_unix_micros(0);
        let lock = AuthError::AccountLocked { retry_at: Timestamp::from_unix_micros(61_000_000) };
        let error = ServerError::from_auth(lock, now);
        assert_eq!(error.retry_after_secs(), Some(61));
    }
}
