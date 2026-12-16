// SPDX-License-Identifier: AGPL-3.0-only
//! The record of sign-in attempts (`sign_in_attempts`), and the limits read from it.
//!
//! Every attempt is recorded with the email typed (normalised, or none if it was not an
//! address), the client's address and its outcome. Refused attempts (locked, rate-limited) are
//! recorded too, for the audit, but only failures count towards the limits, so a lock ends when
//! its window has passed however often someone knocks. A wrong second-factor code (`wrong_code`)
//! is a failure too; an attempt that stopped for want of a code (`code_required`) is neither a
//! failure nor a success. Both name the user whose password was right, and a user's wrong codes
//! of the last day are counted for the limit on codes ([`wrong_code_lock`]).
//!
//! Attempts on one email are serialised with a transaction-scoped advisory lock, so parallel
//! guesses can't all pass the lockout check before any of them is recorded.
//!
//! A sign-in through a directory (`crate::directory`) is keyed the same way, by the name typed, in
//! the same key space as emails, so the two ways in share one limit. It asks the directory with no
//! transaction held, so from the check of its limits until the directory answers it is a row in
//! `directory_sign_ins`, and every count here counts those rows of the last minute as failures:
//! parallel guesses can't all pass the check while the directory is asked.

use std::net::IpAddr;
use std::time::Duration;

use sqlx::PgConnection;

use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::{Principal, TenantId, UserId};
use crate::limits::{
    ACCOUNT_LOCKOUT, ADDRESS_RATE_LIMIT, FailureLimit, RecentFailures, WRONG_CODE_LIMIT,
};

/// How long a directory sign-in under way counts as a failure; one older than this was never
/// finished (the directory's own time limit is 15 seconds), and is deleted by the next one.
pub(crate) const DIRECTORY_SIGN_IN_COUNTS_FOR: Duration = Duration::from_mins(1);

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
    /// The password of this user was right and the second factor's code was not.
    WrongCode(UserId),
    /// The password of this user was right and no code came, though their factor is on.
    CodeRequired(UserId),
}

impl Outcome {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Refused => "refused",
            Self::WrongCode(_) => "wrong_code",
            Self::CodeRequired(_) => "code_required",
        }
    }

    /// The user the attempt names: only one that reached the second factor does.
    const fn user(self) -> Option<UserId> {
        match self {
            Self::WrongCode(user) | Self::CodeRequired(user) => Some(user),
            Self::Succeeded | Self::Failed | Self::Refused => None,
        }
    }
}

/// Waits until no other transaction is signing in with the same email (or, with no email, from
/// the same address) in the same tenant; the lock ends with the transaction.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn lock(conn: &mut PgConnection, attempt: &Attempt<'_>) -> Result<(), AuthError> {
    match attempt.email {
        Some(email) => lock_key(conn, (attempt.tenant, &format!("email {email}"))).await,
        None => lock_address(conn, attempt).await,
    }
}

/// Waits until no other transaction that takes this lock is signing in from the same address in the
/// same tenant; the lock ends with the transaction. Taken after [`lock`], never before it, so two
/// sign-ins cannot wait for each other.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn lock_address(
    conn: &mut PgConnection,
    attempt: &Attempt<'_>,
) -> Result<(), AuthError> {
    lock_key(conn, (attempt.tenant, &format!("address {}", attempt.client_address))).await
}

async fn lock_key(
    conn: &mut PgConnection,
    (tenant, key): (TenantId, &str),
) -> Result<(), AuthError> {
    sqlx::query(
        "SELECT pg_advisory_xact_lock(\
             hashtextextended(format('erpcraft sign-in %s %s', $1::bigint, $2::text), 0))",
    )
    .bind(tenant.0)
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
           (tenant_id, attempted_at, email, client_address, outcome, user_id) \
         VALUES ($1, 'epoch'::timestamptz + $2::bigint * interval '1 microsecond', \
                 $3, $4::inet, $5, $6)",
    )
    .bind(attempt.tenant.0)
    .bind(attempt.now.unix_micros())
    .bind(attempt.email)
    .bind(attempt.client_address.to_string())
    .bind(outcome.as_str())
    .bind(outcome.user().map(|user| user.0))
    .execute(conn)
    .await?;
    Ok(())
}

/// The refusal of a code from the authenticator app for `principal` at `now`, if their wrong codes
/// of the last day have reached the limit ([`WRONG_CODE_LIMIT`]). A successful sign-in does not
/// clear them; the refusal ends when the oldest leaves the window.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn wrong_code_lock(
    conn: &mut PgConnection,
    principal: Principal,
    now: Timestamp,
) -> Result<Option<AuthError>, AuthError> {
    let row: (i64, Option<i64>) = sqlx::query_as(
        "SELECT count(*), (extract(epoch FROM min(attempted_at)) * 1000000)::bigint \
           FROM sign_in_attempts \
          WHERE tenant_id = $1 AND user_id = $2 AND outcome = 'wrong_code' \
            AND attempted_at > 'epoch'::timestamptz + $3::bigint * interval '1 microsecond'",
    )
    .bind(principal.tenant_id.0)
    .bind(principal.user_id.0)
    .bind(window_start(WRONG_CODE_LIMIT, now).unix_micros())
    .fetch_one(conn)
    .await?;
    Ok(WRONG_CODE_LIMIT
        .check(recent_failures(row), now)
        .err()
        .map(|retry_at| AuthError::AccountLocked { retry_at }))
}

/// Failures from the attempt's address inside `limit`'s window, with the directory sign-ins from
/// it under way.
async fn address_failures(
    conn: &mut PgConnection,
    attempt: &Attempt<'_>,
    limit: FailureLimit,
) -> Result<RecentFailures, AuthError> {
    let row: (i64, Option<i64>) = sqlx::query_as(
        "SELECT count(*), (extract(epoch FROM min(f.at)) * 1000000)::bigint \
           FROM (SELECT a.attempted_at AS at FROM sign_in_attempts AS a \
                  WHERE a.tenant_id = $1 AND a.client_address = $2::inet \
                    AND a.outcome IN ('failed', 'wrong_code') \
                    AND a.attempted_at > \
                        'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
                 UNION ALL \
                 SELECT d.started_at - $5::bigint * interval '1 microsecond' \
                   FROM directory_sign_ins AS d \
                  WHERE d.tenant_id = $1 AND d.client_address = $2::inet \
                    AND d.started_at > \
                        'epoch'::timestamptz + $4::bigint * interval '1 microsecond') AS f",
    )
    .bind(attempt.tenant.0)
    .bind(attempt.client_address.to_string())
    .bind(window_start(limit, attempt.now).unix_micros())
    .bind(under_way_since(attempt.now).unix_micros())
    .bind(counts_less(limit))
    .fetch_one(conn)
    .await?;
    Ok(recent_failures(row))
}

/// Failures for `email` inside `limit`'s window and after its last successful sign-in, with the
/// directory sign-ins with that name under way.
async fn account_failures(
    conn: &mut PgConnection,
    (tenant, email, now): (TenantId, &str, Timestamp),
    limit: FailureLimit,
) -> Result<RecentFailures, AuthError> {
    let row: (i64, Option<i64>) = sqlx::query_as(
        "SELECT count(*), (extract(epoch FROM min(f.at)) * 1000000)::bigint \
           FROM (SELECT a.attempted_at AS at FROM sign_in_attempts AS a \
                  WHERE a.tenant_id = $1 AND a.email = $2 \
                    AND a.outcome IN ('failed', 'wrong_code') \
                    AND a.attempted_at > \
                        'epoch'::timestamptz + $3::bigint * interval '1 microsecond' \
                    AND a.attempted_at > coalesce( \
                            (SELECT max(s.attempted_at) FROM sign_in_attempts AS s \
                              WHERE s.tenant_id = $1 AND s.email = $2 \
                                AND s.outcome = 'succeeded'), \
                            '-infinity'::timestamptz) \
                 UNION ALL \
                 SELECT d.started_at - $5::bigint * interval '1 microsecond' \
                   FROM directory_sign_ins AS d \
                  WHERE d.tenant_id = $1 AND d.user_name = $2 \
                    AND d.started_at > \
                        'epoch'::timestamptz + $4::bigint * interval '1 microsecond') AS f",
    )
    .bind(tenant.0)
    .bind(email)
    .bind(window_start(limit, now).unix_micros())
    .bind(under_way_since(now).unix_micros())
    .bind(counts_less(limit))
    .fetch_one(conn)
    .await?;
    Ok(recent_failures(row))
}

/// Directory sign-ins under way that started after this time count at `now`.
pub(crate) fn under_way_since(now: Timestamp) -> Timestamp {
    now.checked_sub(DIRECTORY_SIGN_IN_COUNTS_FOR).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// How much sooner a directory sign-in under way stops counting than a failure in `limit`'s window,
/// in microseconds. The counts above date it back by this much, so the time a refusal ends is the
/// time it stops counting.
fn counts_less(limit: FailureLimit) -> i64 {
    let sooner = limit.window.saturating_sub(DIRECTORY_SIGN_IN_COUNTS_FOR);
    i64::try_from(sooner.as_micros()).unwrap_or(i64::MAX)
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
