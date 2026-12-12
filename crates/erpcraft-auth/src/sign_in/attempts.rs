// SPDX-License-Identifier: AGPL-3.0-only
//! The record of sign-in attempts (`sign_in_attempts`), and the limits read from it.
//!
//! Every attempt is recorded with the email typed (normalised, or none if it was not an
//! address), the client's address and its outcome. Refused attempts (locked, rate-limited) are
//! recorded too, for the audit, but only failures count towards the limits, so a lock ends when
//! its window has passed however often someone knocks.
//!
//! Attempts on one email are serialised with a transaction-scoped advisory lock, so parallel
//! guesses can't all pass the lockout check before any of them is recorded.

use std::net::IpAddr;

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::TenantId;
use crate::limits::{ACCOUNT_LOCKOUT, ADDRESS_RATE_LIMIT, FailureLimit, RecentFailures};

/// One sign-in attempt, before its outcome is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Attempt<'input> {
    pub(crate) tenant: TenantId,
    /// The normalised email, or `None` when what was typed is not an address.
    pub(crate) email: Option<&'input str>,
    pub(crate) client_address: IpAddr,
    pub(crate) now: Timestamp,
}

/// How an attempt ended, as stored in `sign_in_attempts.outcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Signed in.
    Succeeded,
    /// Wrong email, wrong password or disabled user.
    Failed,
    /// Refused unchecked: the account was locked or the address rate-limited.
    Refused,
}

impl Outcome {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Refused => "refused",
        }
    }
}

/// Waits until no other transaction is signing in with the same email (or, with no email, from
/// the same address) in the same tenant; the lock ends with the transaction.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn lock(conn: &mut PgConnection, attempt: &Attempt<'_>) -> Result<(), AuthError> {
    let key = match attempt.email {
        Some(email) => format!("email {email}"),
        None => format!("address {}", attempt.client_address),
    };
    sqlx::query(
        "SELECT pg_advisory_xact_lock(\
             hashtextextended(format('erpcraft sign-in %s %s', $1::bigint, $2::text), 0))",
    )
    .bind(attempt.tenant.0)
    .bind(key)
    .execute(conn)
    .await?;
    Ok(())
}

/// The refusal, if the address is rate-limited or the email locked at the attempt's time.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn limit_refusal(
    conn: &mut PgConnection,
    attempt: &Attempt<'_>,
) -> Result<Option<AuthError>, AuthError> {
    let from_address = address_failures(conn, attempt, ADDRESS_RATE_LIMIT).await?;
    if let Err(retry_at) = ADDRESS_RATE_LIMIT.check(from_address, attempt.now) {
        return Ok(Some(AuthError::RateLimited { retry_at }));
    }
    let Some(email) = attempt.email else {
        return Ok(None);
    };
    account_lock(conn, (attempt.tenant, email, attempt.now)).await
}

/// The lock on `email`'s account in `tenant` at `now`, if its failed sign-ins have locked it:
/// what a sign-in is refused with, and anything else that checks the account's password.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn account_lock(
    conn: &mut PgConnection,
    (tenant, email, now): (TenantId, &str, Timestamp),
) -> Result<Option<AuthError>, AuthError> {
    let for_account = account_failures(conn, (tenant, email, now), ACCOUNT_LOCKOUT).await?;
    Ok(ACCOUNT_LOCKOUT
        .check(for_account, now)
        .err()
        .map(|retry_at| AuthError::AccountLocked { retry_at }))
}

/// Records the attempt with its outcome.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn record(
    conn: &mut PgConnection,
    attempt: &Attempt<'_>,
    outcome: Outcome,
) -> Result<(), AuthError> {
    sqlx::query(
        "INSERT INTO sign_in_attempts \
           (tenant_id, attempted_at, email, client_address, outcome) \
         VALUES ($1, 'epoch'::timestamptz + $2::bigint * interval '1 microsecond', \
                 $3, $4::inet, $5)",
    )
    .bind(attempt.tenant.0)
    .bind(attempt.now.unix_micros())
    .bind(attempt.email)
    .bind(attempt.client_address.to_string())
    .bind(outcome.as_str())
    .execute(conn)
    .await?;
    Ok(())
}

/// Failures from the attempt's address inside `limit`'s window.
async fn address_failures(
    conn: &mut PgConnection,
    attempt: &Attempt<'_>,
    limit: FailureLimit,
) -> Result<RecentFailures, AuthError> {
    let row: (i64, Option<i64>) = sqlx::query_as(
        "SELECT count(*), (extract(epoch FROM min(attempted_at)) * 1000000)::bigint \
           FROM sign_in_attempts \
          WHERE tenant_id = $1 AND client_address = $2::inet AND outcome = 'failed' \
            AND attempted_at > 'epoch'::timestamptz + $3::bigint * interval '1 microsecond'",
    )
    .bind(attempt.tenant.0)
    .bind(attempt.client_address.to_string())
    .bind(window_start(limit, attempt.now).unix_micros())
    .fetch_one(conn)
    .await?;
    Ok(recent_failures(row))
}

/// Failures for `email` inside `limit`'s window and after its last successful sign-in.
async fn account_failures(
    conn: &mut PgConnection,
    (tenant, email, now): (TenantId, &str, Timestamp),
    limit: FailureLimit,
) -> Result<RecentFailures, AuthError> {
    let row: (i64, Option<i64>) = sqlx::query_as(
        "SELECT count(*), (extract(epoch FROM min(f.attempted_at)) * 1000000)::bigint \
           FROM sign_in_attempts AS f \
          WHERE f.tenant_id = $1 AND f.email = $2 AND f.outcome = 'failed' \
            AND f.attempted_at > 'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
            AND f.attempted_at > coalesce( \
                    (SELECT max(s.attempted_at) FROM sign_in_attempts AS s \
                      WHERE s.tenant_id = $1 AND s.email = $2 AND s.outcome = 'succeeded'), \
                    '-infinity'::timestamptz)",
    )
    .bind(tenant.0)
    .bind(email)
    .bind(window_start(limit, now).unix_micros())
    .fetch_one(conn)
    .await?;
    Ok(recent_failures(row))
}

/// The start of `limit`'s window at `now`; the epoch if the window reaches before any time
/// representable (only possible with a clock that is badly wrong).
fn window_start(limit: FailureLimit, now: Timestamp) -> Timestamp {
    limit.window_start(now).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// A count and oldest time as read from the database.
fn recent_failures((count, oldest): (i64, Option<i64>)) -> RecentFailures {
    RecentFailures {
        count: u32::try_from(count).unwrap_or(u32::MAX),
        oldest: oldest.map(Timestamp::from_unix_micros),
    }
}
