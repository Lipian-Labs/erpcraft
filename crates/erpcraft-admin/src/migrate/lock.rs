// SPDX-License-Identifier: AGPL-3.0-only
//! Waiting for the migration lock for a set time, not for ever.
//!
//! sqlx's `lock` runs `pg_advisory_lock`, which waits for as long as another session holds the
//! lock: also when that session's program died and left its connection open. Postgres's
//! `lock_timeout` bounds every wait for a lock, an advisory lock included, and ends the statement
//! with `55P03` (lock_not_available) when it runs out. So the setting is put on the session for
//! sqlx's `lock` alone and put back as it was once the lock is held: the migrations' own
//! statements wait as they did before.
//!
//! No wait at all cannot be said with the setting (`0` turns the timeout off), so [`LockWait`] of
//! zero seconds is Postgres's shortest timeout, one millisecond.
//!
//! When the wait runs out the session's setting is left changed: the caller drops the connection
//! after any error (see `apply.rs`).

use std::error::Error;

use sqlx::PgConnection;
use sqlx::migrate::{Migrate, MigrateError};

use crate::error::AdminError;

/// How long `migrate` waits for the lock when `--lock-timeout` is not given, in seconds.
pub const DEFAULT_LOCK_WAIT_SECS: u32 = 60;

/// Milliseconds in a second: `lock_timeout` is set in milliseconds.
const MILLIS_PER_SEC: u64 = 1_000;

/// The longest `lock_timeout` Postgres takes (a 32-bit count of milliseconds, about 24 days); a
/// longer wait asked for is held to it.
const LONGEST_LOCK_TIMEOUT_MILLIS: u64 = 2_147_483_647;

/// The shortest `lock_timeout` that is one: `0` would wait without end.
const SHORTEST_LOCK_TIMEOUT_MILLIS: u64 = 1;

/// Postgres's SQLSTATE for a lock not had within `lock_timeout`.
const LOCK_NOT_AVAILABLE: &str = "55P03";

/// The session's `lock_timeout`, as text that sets it back.
const READ_LOCK_TIMEOUT: &str = "SELECT current_setting('lock_timeout')";

/// Sets the session's `lock_timeout` to `$1`.
const SET_LOCK_TIMEOUT: &str = "SELECT set_config('lock_timeout', $1, false)";

/// How long `migrate` waits for another run's lock before it gives up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockWait {
    seconds: u32,
}

impl LockWait {
    /// The longest wait in seconds: what Postgres's `lock_timeout`, a count of milliseconds in
    /// 31 bits, can hold (a little under 25 days).
    pub const LONGEST_SECS: u32 = 2_147_483;

    /// A wait of `seconds` as an operator typed it; `None` past [`Self::LONGEST_SECS`], which
    /// the database could not wait for.
    pub const fn within_limit(seconds: u32) -> Option<Self> {
        if seconds > Self::LONGEST_SECS { None } else { Some(Self::seconds(seconds)) }
    }

    /// A wait of `seconds`; `0` does not wait.
    pub const fn seconds(seconds: u32) -> Self {
        Self { seconds }
    }

    /// The wait in seconds.
    pub const fn as_secs(self) -> u32 {
        self.seconds
    }

    /// The wait as a value of `lock_timeout`, within what Postgres takes.
    fn timeout_setting(self) -> String {
        let millis = u64::from(self.seconds)
            .saturating_mul(MILLIS_PER_SEC)
            .clamp(SHORTEST_LOCK_TIMEOUT_MILLIS, LONGEST_LOCK_TIMEOUT_MILLIS);
        format!("{millis}ms")
    }
}

impl Default for LockWait {
    fn default() -> Self {
        Self::seconds(DEFAULT_LOCK_WAIT_SECS)
    }
}

/// Takes sqlx's migration lock on `conn`, waiting at most `wait` for another session to release
/// it.
///
/// # Errors
/// [`AdminError::MigrationRunning`] when the wait runs out; what the migrator's `lock` fails
/// with otherwise; [`AdminError::Database`]. After an error, drop `conn`.
pub(super) async fn lock_within(conn: &mut PgConnection, wait: LockWait) -> Result<(), AdminError> {
    let previous: String = sqlx::query_scalar(READ_LOCK_TIMEOUT)
        .fetch_one(&mut *conn)
        .await
        .map_err(AdminError::database("reading the lock timeout"))?;
    set_lock_timeout(conn, &wait.timeout_setting()).await?;
    match conn.lock().await {
        Ok(()) => {}
        Err(error) if is_lock_timeout(&error) => {
            return Err(AdminError::MigrationRunning {
                waited_secs: wait.as_secs(),
                source: error,
            });
        }
        Err(error) => return Err(error.into()),
    }
    set_lock_timeout(conn, &previous).await
}

async fn set_lock_timeout(conn: &mut PgConnection, setting: &str) -> Result<(), AdminError> {
    sqlx::query(SET_LOCK_TIMEOUT)
        .bind(setting)
        .execute(conn)
        .await
        .map_err(AdminError::database("setting the lock timeout"))?;
    Ok(())
}

/// `true` if `error`, or one of its causes, is Postgres ending a wait for a lock.
fn is_lock_timeout(error: &MigrateError) -> bool {
    let mut cause: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(current) = cause {
        let is_timeout = current
            .downcast_ref::<sqlx::Error>()
            .and_then(sqlx::Error::as_database_error)
            .and_then(|database| database.code())
            .is_some_and(|code| code == LOCK_NOT_AVAILABLE);
        if is_timeout {
            return true;
        }
        cause = current.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_wait_is_a_minute() {
        assert_eq!(LockWait::default().as_secs(), 60);
        assert_eq!(LockWait::default().timeout_setting(), "60000ms");
    }

    #[test]
    fn no_wait_is_the_shortest_timeout_and_never_none() {
        assert_eq!(LockWait::seconds(0).timeout_setting(), "1ms");
    }

    #[test]
    fn a_wait_longer_than_postgres_takes_is_held_to_its_longest() {
        // 2,147,483 s is 2,147,483,000 ms, under the limit; one second more is over it.
        assert_eq!(LockWait::seconds(2_147_483).timeout_setting(), "2147483000ms");
        assert_eq!(LockWait::seconds(2_147_484).timeout_setting(), "2147483647ms");
        assert_eq!(LockWait::seconds(u32::MAX).timeout_setting(), "2147483647ms");
    }

    #[test]
    fn an_error_that_is_no_lock_timeout_is_not_taken_for_one() {
        assert!(!is_lock_timeout(&MigrateError::VersionMissing(1)));
        assert!(!is_lock_timeout(&MigrateError::Execute(sqlx::Error::PoolTimedOut)));
    }
}
