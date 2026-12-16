// SPDX-License-Identifier: AGPL-3.0-only
//! [`ServerError`]: every way a request can fail, with its cause kept for the log. What the
//! client sees is decided in one place, `super::map::api_error`.

use axum::extract::rejection::BytesRejection;
use erpcraft_audit::AuditLogError;
use erpcraft_auth::clock::Timestamp;
use erpcraft_auth::{AuthError, TokenRefusal};
use erpcraft_files::FileError;
use erpcraft_meta::MetaError;
use erpcraft_permissions::PermissionError;
use erpcraft_records::RecordError;
use thiserror::Error;

use super::agent::AgentRefusal;
use crate::auth::{DirectoryFailure, ProviderFailure};
use crate::db::is_serialization_failure;
use crate::two_factor::TwoFactorRefusal;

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
    /// A record's history could not be read: refused or missing (answered as a missing record
    /// either way), a bad page, or a failure underneath.
    #[error("the record's history could not be read")]
    History(#[source] AuditLogError),
    /// A read of one record that the user may not see, or a refused write to one they may not
    /// read either. The client is answered exactly as for a missing record, so a refusal never
    /// tells it the record exists; the refusal (the source) goes to the log only.
    #[error("the record is hidden from this user")]
    Hidden(#[source] RecordError),
    /// The body is over the limit.
    #[error("the body is too large")]
    PayloadTooLarge,
    /// The body could not be read: over the limit (shown as [`ServerError::PayloadTooLarge`])
    /// or cut off.
    #[error("the body could not be read")]
    BodyRejected(#[source] BytesRejection),
    /// Part of the request (the body's JSON, the path, the query) is not what the route takes.
    #[error("the request is malformed: {message}")]
    Malformed {
        /// What the client is told, safely: what the part should be.
        message: &'static str,
        /// Why it could not be read (serde's, Axum's or the parser's error).
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A time could not be written in ISO 8601.
    #[error("a time is outside the calendar's range")]
    TimeOutOfRange(#[source] jiff::Error),
    /// A stored idempotent response could not be written as, or read back from, JSON.
    #[error("{what}")]
    StoredJson {
        /// Which way it failed.
        what: &'static str,
        /// serde's error.
        #[source]
        source: serde_json::Error,
    },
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
    /// The attachment service refused or failed: a file that failed a check (shown with its
    /// message, which is safe), or a failure of the store or the database. Its refusals and
    /// missing records reach the client as the record routes' (`crate::attachments`).
    #[error("the attachment service failed")]
    Files(#[source] FileError),
    /// The rights of the caller could not be read: a database failure (a refusal is never one
    /// here: the meta routes read rights, they ask for none).
    #[error("the caller's rights could not be read")]
    Permissions(#[source] PermissionError),
    /// A description of the schema (its routes or views) could not be made; never for the
    /// schema the server started with.
    #[error("the schema could not be described")]
    Meta(#[source] MetaError),
    /// No record type the caller has any right on has this name: unknown, a child record type,
    /// or one the caller may not use, all answered alike.
    #[error("no such record type for this user")]
    NoSuchRecordType,
    /// No content store is configured, so attachments are off.
    #[error("no content store is configured")]
    AttachmentsNotConfigured,
    /// The tenant has no sign-in provider, or there is no such tenant: answered alike.
    #[error("the tenant has no sign-in provider, or there is no such tenant")]
    NoSignInProvider,
    /// The tenant's sign-in provider could not be used (`crate::auth`).
    #[error("signing in through the tenant's provider failed")]
    SignInProvider(#[source] ProviderFailure),
    /// The tenant's directory could not be asked (`crate::auth`).
    #[error("signing in through the tenant's directory failed")]
    SignInDirectory(#[source] DirectoryFailure),
    /// The one-time code that ends a sign-in through a provider was refused.
    #[error("the one-time code was refused: {0:?}")]
    CodeRefused(TokenRefusal),
    /// This server refused a two-factor request on its own: an API key, or no usable key
    /// (`crate::two_factor`).
    #[error("two-factor sign-in was refused")]
    TwoFactor(#[source] TwoFactorRefusal),
    /// An agent was refused before any record route was asked (`crate::mcp`).
    #[error("the agent was refused")]
    Agent(#[source] AgentRefusal),
    /// Something that should not happen; the text says what, for the log.
    #[error("internal error: {0}")]
    Internal(&'static str),
}

impl ServerError {
    /// [`ServerError::Malformed`]: the client is told `message`; `source` goes to the log.
    pub(crate) fn malformed(
        message: &'static str,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self::Malformed { message, source: source.into() }
    }

    /// [`ServerError::Malformed`] for a body that may hold a password or a code: the log gets
    /// serde's kind of error and where it stopped, never its text, which can quote a value it read
    /// (`invalid type: integer 123456`).
    pub(crate) fn malformed_secret(message: &'static str, source: &serde_json::Error) -> Self {
        let (kind, line, column) = (source.classify(), source.line(), source.column());
        Self::malformed(message, format!("{kind:?} error at line {line}, column {column}"))
    }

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
            Self::Database(error)
            | Self::Auth(AuthError::Database(error))
            | Self::Files(FileError::Database(error)) => is_serialization_failure(error),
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
    fn a_body_that_may_hold_a_secret_logs_where_it_failed_and_not_what_it_read() {
        let source = serde_json::from_str::<String>("12345").unwrap_err();
        let error = ServerError::malformed_secret("Not JSON.", &source);
        let logged = super::super::chain(&error);
        assert!(logged.contains("line 1") && !logged.contains("12345"), "{logged}");
    }

    #[test]
    fn a_sign_in_lock_becomes_a_rate_limit_with_its_seconds() {
        let now = Timestamp::from_unix_micros(0);
        let lock = AuthError::AccountLocked { retry_at: Timestamp::from_unix_micros(61_000_000) };
        let error = ServerError::from_auth(lock, now);
        assert_eq!(error.retry_after_secs(), Some(61));
    }
}
