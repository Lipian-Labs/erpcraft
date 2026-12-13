// SPDX-License-Identifier: AGPL-3.0-only
//! Which migrations the database holds, compared with the ones this program embeds
//! (`erpcraft_db::MIGRATOR`). Reading changes nothing: when sqlx's table does not exist yet,
//! nothing is applied.

use erpcraft_db::MIGRATOR;
use sqlx::{FromRow, PgConnection};

use crate::error::AdminError;

/// Whether sqlx's table exists, in the search path as sqlx looks for it.
const TABLE_EXISTS: &str = "SELECT to_regclass('_sqlx_migrations') IS NOT NULL";

/// Every migration sqlx recorded.
const READ_APPLIED: &str =
    "SELECT version, success, checksum FROM _sqlx_migrations ORDER BY version";

/// A row of sqlx's table.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct AppliedRow {
    /// The migration's version.
    pub version: i64,
    /// `false` when it is recorded as failed.
    pub success: bool,
    /// The SHA-384 of its SQL when it was applied.
    pub checksum: Vec<u8>,
}

/// A migration this program embeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Embedded<'migration> {
    /// Its version.
    pub version: i64,
    /// Its description, from its file name.
    pub description: &'migration str,
    /// The SHA-384 of its SQL.
    pub checksum: &'migration [u8],
}

/// Where one embedded migration stands in the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Applied, with the contents this program holds.
    Applied,
    /// Not applied yet.
    Pending,
    /// Applied with other contents.
    Modified,
    /// Recorded as failed.
    Failed,
}

/// One embedded migration and where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its version.
    pub version: i64,
    /// Its description.
    pub description: String,
    /// Where it stands.
    pub state: State,
}

/// The database's migrations next to the program's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Every embedded migration, oldest first.
    pub entries: Vec<Entry>,
    /// Versions the database holds that this program does not.
    pub unknown: Vec<i64>,
}

impl Status {
    /// Compares the `embedded` migrations with the `applied` rows.
    pub fn compare(embedded: &[Embedded<'_>], applied: &[AppliedRow]) -> Self {
        let entries = embedded
            .iter()
            .map(|migration| {
                let row = applied.iter().find(|row| row.version == migration.version);
                let state = match row {
                    None => State::Pending,
                    Some(row) if !row.success => State::Failed,
                    Some(row) if row.checksum != migration.checksum => State::Modified,
                    Some(_) => State::Applied,
                };
                let description = migration.description.to_owned();
                Entry { version: migration.version, description, state }
            })
            .collect();
        let unknown = applied
            .iter()
            .filter(|row| !embedded.iter().any(|migration| migration.version == row.version))
            .map(|row| row.version)
            .collect();
        Self { entries, unknown }
    }

    /// How many migrations are pending.
    pub fn pending(&self) -> usize {
        self.entries.iter().filter(|entry| entry.state == State::Pending).count()
    }

    /// The first thing that must stop every command: a failed or modified migration, or one the
    /// program does not know.
    pub fn problem(&self) -> Option<AdminError> {
        let first = self.entries.iter().find_map(|entry| match entry.state {
            State::Failed => Some(AdminError::MigrationFailed { version: entry.version }),
            State::Modified => Some(AdminError::MigrationModified { version: entry.version }),
            State::Applied | State::Pending => None,
        });
        let unknown =
            || self.unknown.first().map(|&version| AdminError::MigrationUnknown { version });
        first.or_else(unknown)
    }
}

/// The migrations this program embeds, up migrations only, oldest first.
pub fn embedded() -> Vec<Embedded<'static>> {
    MIGRATOR
        .iter()
        .filter(|migration| !migration.migration_type.is_down_migration())
        .map(|migration| Embedded {
            version: migration.version,
            description: migration.description.as_ref(),
            checksum: migration.checksum.as_ref(),
        })
        .collect()
}

/// sqlx's rows, or none when its table does not exist yet.
///
/// # Errors
/// [`AdminError::Database`].
pub async fn read_applied(conn: &mut PgConnection) -> Result<Vec<AppliedRow>, AdminError> {
    let action = "reading the applied migrations";
    let exists: bool = sqlx::query_scalar(TABLE_EXISTS)
        .fetch_one(&mut *conn)
        .await
        .map_err(AdminError::database(action))?;
    if !exists {
        return Ok(Vec::new());
    }
    sqlx::query_as(READ_APPLIED).fetch_all(conn).await.map_err(AdminError::database(action))
}

/// The database's status against this program's migrations.
///
/// # Errors
/// [`AdminError::Database`].
pub async fn read_status(conn: &mut PgConnection) -> Result<Status, AdminError> {
    let applied = read_applied(conn).await?;
    Ok(Status::compare(&embedded(), &applied))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: Embedded<'static> = Embedded { version: 1, description: "old", checksum: b"a" };
    const NEW: Embedded<'static> = Embedded { version: 2, description: "new", checksum: b"b" };

    fn row(version: i64, success: bool, checksum: &[u8]) -> AppliedRow {
        AppliedRow { version, success, checksum: checksum.to_vec() }
    }

    fn states(status: &Status) -> Vec<State> {
        status.entries.iter().map(|entry| entry.state).collect()
    }

    #[test]
    fn an_empty_database_has_everything_pending() {
        let status = Status::compare(&[OLD, NEW], &[]);
        assert_eq!(states(&status), [State::Pending, State::Pending]);
        assert_eq!(status.pending(), 2);
        assert!(status.problem().is_none());
    }

    #[test]
    fn applied_migrations_are_told_from_pending_ones() {
        let status = Status::compare(&[OLD, NEW], &[row(1, true, b"a")]);
        assert_eq!(states(&status), [State::Applied, State::Pending]);
        assert_eq!(status.pending(), 1);
    }

    #[test]
    fn a_changed_checksum_is_a_problem_named_by_version() {
        let status = Status::compare(&[OLD, NEW], &[row(1, true, b"x"), row(2, true, b"b")]);
        assert_eq!(states(&status), [State::Modified, State::Applied]);
        assert!(matches!(status.problem(), Some(AdminError::MigrationModified { version: 1 })));
    }

    #[test]
    fn a_failed_migration_is_a_problem() {
        let status = Status::compare(&[OLD], &[row(1, false, b"a")]);
        assert!(matches!(status.problem(), Some(AdminError::MigrationFailed { version: 1 })));
    }

    #[test]
    fn a_migration_the_program_lacks_is_a_problem() {
        let status = Status::compare(&[OLD], &[row(1, true, b"a"), row(3, true, b"c")]);
        assert_eq!(status.unknown, [3]);
        assert!(matches!(status.problem(), Some(AdminError::MigrationUnknown { version: 3 })));
    }

    #[test]
    fn the_program_embeds_the_roles_migration() {
        let versions: Vec<i64> = embedded().iter().map(|migration| migration.version).collect();
        assert!(versions.contains(&20_261_210_100_000));
        assert!(versions.is_sorted());
    }
}
