// SPDX-License-Identifier: AGPL-3.0-only
//! Applying the pending migrations once, with sqlx's own migrator.
//!
//! sqlx 0.9 locks on Postgres (`sqlx-postgres`'s `migrate.rs`): before anything else
//! `Migrator::run` takes `pg_advisory_lock` on a key made from the database's name (its CRC-32
//! times a constant), a session lock that waits for as long as another holder keeps it, and it
//! releases it after the last migration. Each migration runs in a transaction of its own and is
//! recorded in the same transaction. A second run started meanwhile waits on the lock, then finds
//! every migration recorded and applies nothing. Before applying, sqlx compares the checksum of
//! every applied migration with the embedded one and stops at the first that differs
//! (`VersionMismatch`), and stops when the database holds a migration the program lacks
//! (`VersionMissing`).
//!
//! To report what this run applied, the same lock is taken here first and held around the
//! migrator's run (advisory locks are re-entrant within a session; sqlx's lock and unlock
//! nest inside this pair), so the rows read before and after cannot include another run's work.
//! Taking it here is also where the wait ends: `lock.rs` waits for another run's lock for a set
//! time ([`LockWait`], a minute unless `--lock-timeout` says otherwise) and then gives up with
//! [`AdminError::MigrationRunning`], applying nothing. Once this session holds the lock, sqlx's
//! own `lock` inside `Migrator::run` never waits.
//!
//! On an error the lock may still be held by the connection (sqlx does not release it when a
//! migration fails), so the caller must close or drop the connection, never return it to a pool.

use erpcraft_db::MIGRATOR;
use sqlx::PgConnection;
use sqlx::migrate::Migrate;

use super::lock::{LockWait, lock_within};
use super::status::{AppliedRow, Entry, State, embedded, read_applied};
use crate::error::AdminError;
use crate::privileges::Runner;

/// Applies every pending migration on `conn`, after checking that its role may, and returns
/// those this run applied, oldest first (none when there was nothing to do). Waits for another
/// run's lock for the default time ([`LockWait::default`]).
///
/// # Errors
/// As [`apply_within`]. After an error, drop `conn`.
pub async fn apply(conn: &mut PgConnection) -> Result<Vec<Entry>, AdminError> {
    apply_within(conn, LockWait::default()).await
}

/// As [`apply`], waiting at most `wait` for another run's lock.
///
/// # Errors
/// [`AdminError::Privilege`] before anything runs; [`AdminError::MigrationRunning`] when another
/// session still holds the lock after `wait`; [`AdminError::MigrationModified`],
/// [`AdminError::MigrationUnknown`], [`AdminError::MigrationFailed`],
/// [`AdminError::MigrationNotApplied`] or [`AdminError::Migrate`] from the migrator;
/// [`AdminError::Database`]. After an error, drop `conn`.
pub async fn apply_within(
    conn: &mut PgConnection,
    wait: LockWait,
) -> Result<Vec<Entry>, AdminError> {
    Runner::read(conn).await?.check_can_migrate()?;
    lock_within(conn, wait).await?;
    let before = read_applied(conn).await?;
    MIGRATOR.run(&mut *conn).await?;
    let after = read_applied(conn).await?;
    conn.unlock().await?;
    let newly_applied = embedded()
        .into_iter()
        .filter(|migration| {
            is_applied(&after, migration.version) && !is_applied(&before, migration.version)
        })
        .map(|migration| Entry {
            version: migration.version,
            description: migration.description.to_owned(),
            state: State::Applied,
        })
        .collect();
    Ok(newly_applied)
}

/// `true` if `rows` record `version` as applied successfully.
fn is_applied(rows: &[AppliedRow], version: i64) -> bool {
    rows.iter().any(|row| row.version == version && row.success)
}
