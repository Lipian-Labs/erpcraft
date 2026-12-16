// SPDX-License-Identifier: AGPL-3.0-only
//! One run of the clean-up: expired idempotency keys, then old rate-limit windows, each deleted
//! in batches of at most [`CleanupConfig::effective_batch_size`] rows, one statement (its own
//! transaction) per batch, until a batch comes back short or [`CleanupConfig::max_batches`]
//! have run.
//!
//! Which statement comes next is decided by [`RunPlan`], which knows nothing of the database:
//! before every statement but the run's first it asks whether the job was stopped, so a stop
//! lets the statement in progress finish and no other start, the first statement of the second
//! table included.
//!
//! Each statement calls one of the two functions of erpcraft-db's
//! `20261218090000_api_cleanup_functions.sql`, the application role's only way to delete from
//! these tables: they delete only keys expired for longer than a grace period and only windows
//! older than the retention (never younger than a window plus a grace period), at most a batch
//! per call, and return how many rows went.
//!
//! Last, unless the job was stopped, one statement deletes directory sign-ins nobody finished (a
//! server that stopped while it asked): the tenant's next sign-in does so too, but a name typed
//! must not stay in the database until there is one. They are few, so one batch a run is enough.
//! They are every tenant's, which row-level security (#21) hides from a statement with no tenant
//! set, so the statement calls `directory_delete_unfinished_sign_ins`, a function of the tables'
//! owner that runs only with no tenant set.

use sqlx::postgres::PgPool;
use thiserror::Error;

use crate::config::CleanupConfig;

/// Deletes up to `$1` idempotency keys expired for more than the function's grace period
/// (10 minutes), oldest expiry first; returns how many.
const DELETE_EXPIRED_KEYS: &str = "SELECT api_delete_expired_idempotency_keys($1)";

/// Deletes up to `$1` rate-limit windows that started more than `$2` seconds ago (the function
/// uses at least a window plus a grace period, 660 seconds), oldest first; returns how many.
const DELETE_OLD_WINDOWS: &str = "SELECT api_delete_old_rate_limit_windows($1, $2)";

/// Deletes up to `$1` directory sign-ins of any tenant that began over two minutes ago, and so
/// count no more.
const DELETE_UNFINISHED_SIGN_INS: &str = "SELECT directory_delete_unfinished_sign_ins($1)";

/// Which table a statement cleans, in the order a run cleans them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    /// `api_idempotency_keys`, rows past their expiry.
    IdempotencyKeys,
    /// `api_rate_limits`, windows older than the retention.
    RateLimitWindows,
}

impl Table {
    /// The table a run cleans after this one, if any.
    fn next(self) -> Option<Self> {
        match self {
            Self::IdempotencyKeys => Some(Self::RateLimitWindows),
            Self::RateLimitWindows => None,
        }
    }

    /// `error` as the failure of a statement on this table.
    fn failed(self, error: sqlx::Error) -> CleanupError {
        match self {
            Self::IdempotencyKeys => CleanupError::IdempotencyKeys(error),
            Self::RateLimitWindows => CleanupError::RateLimitWindows(error),
        }
    }
}

/// Why a clean-up run stopped. The rows deleted before the failure stay deleted (each batch
/// commits on its own); the next run carries on.
#[derive(Debug, Error)]
pub enum CleanupError {
    /// Deleting expired idempotency keys failed.
    #[error("expired idempotency keys could not be deleted")]
    IdempotencyKeys(#[source] sqlx::Error),
    /// Deleting old rate-limit windows failed.
    #[error("old rate-limit windows could not be deleted")]
    RateLimitWindows(#[source] sqlx::Error),
    /// Deleting directory sign-ins nobody finished failed.
    #[error("unfinished directory sign-ins could not be deleted")]
    DirectorySignIns(#[source] sqlx::Error),
}

impl CleanupError {
    /// `true` when the pool is closed: the server is stopping, and the job ends.
    pub fn is_pool_closed(&self) -> bool {
        let (Self::IdempotencyKeys(error)
        | Self::RateLimitWindows(error)
        | Self::DirectorySignIns(error)) = self;
        matches!(error, sqlx::Error::PoolClosed)
    }
}

/// What one clean-up run deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// Expired idempotency keys.
    pub keys: u64,
    /// Old rate-limit windows.
    pub windows: u64,
}

impl CleanupReport {
    /// Counts `deleted` rows of `table`.
    fn add(&mut self, table: Table, deleted: u64) {
        let count = match table {
            Table::IdempotencyKeys => &mut self.keys,
            Table::RateLimitWindows => &mut self.windows,
        };
        *count = count.saturating_add(deleted);
    }
}

/// The order of one run's statements: which table the next one cleans, or that the run is over.
#[derive(Debug)]
struct RunPlan {
    /// The table the next statement cleans; `None` once the run is over.
    table: Option<Table>,
    /// Statements run on the current table.
    batches: u32,
    /// Statements run in the whole run.
    statements: u32,
    /// Rows a full batch deletes.
    batch_size: u64,
    /// Statements per table at most.
    max_batches: u32,
}

impl RunPlan {
    fn new(config: &CleanupConfig) -> Self {
        Self {
            table: Some(Table::IdempotencyKeys),
            batches: 0,
            statements: 0,
            batch_size: u64::from(config.effective_batch_size()),
            max_batches: config.max_batches.max(1),
        }
    }

    /// The table of the next statement, or `None` when the run is over. `stopped` says whether
    /// the job was stopped; it counts before every statement but the run's first.
    fn next(&mut self, stopped: bool) -> Option<Table> {
        if stopped && self.statements > 0 {
            self.table = None;
        }
        self.table
    }

    /// Records that a statement on the current table deleted `deleted` rows: a short batch, or
    /// the last batch a table may have, moves the run to the next table.
    fn record(&mut self, deleted: u64) {
        self.statements = self.statements.saturating_add(1);
        self.batches = self.batches.saturating_add(1);
        if deleted < self.batch_size || self.batches >= self.max_batches {
            self.table = self.table.and_then(Table::next);
            self.batches = 0;
        }
    }
}

/// Runs one clean-up now on `pool`, which must act as the application role, with `config`'s
/// batch sizes and retention (its interval plays no part), and returns what it deleted. It does
/// not sweep attachment content: it has no content store. The background job runs this and then
/// the attachment sweep; an embedding application's scheduler that wants both calls
/// `AppState::run_cleanup_once`, which does the same. This one is for tests and for a server
/// with no content store.
///
/// # Errors
/// [`CleanupError`] naming the table whose delete failed.
pub async fn run_cleanup(
    pool: &PgPool,
    config: &CleanupConfig,
) -> Result<CleanupReport, CleanupError> {
    run_once(pool, config, || false).await
}

/// One run: both tables, in batches, then the unfinished directory sign-ins, until done or until
/// `stopped` says so between two statements.
///
/// # Errors
/// [`CleanupError`] naming the table whose delete failed.
pub(crate) async fn run_once(
    pool: &PgPool,
    config: &CleanupConfig,
    stopped: impl Fn() -> bool,
) -> Result<CleanupReport, CleanupError> {
    let mut plan = RunPlan::new(config);
    let mut report = CleanupReport::default();
    while let Some(table) = plan.next(stopped()) {
        let deleted = delete_batch(pool, table, config).await;
        let deleted = deleted.map_err(|error| table.failed(error))?;
        report.add(table, deleted);
        plan.record(deleted);
    }
    if !stopped() {
        let delete = sqlx::query(DELETE_UNFINISHED_SIGN_INS).bind(batch_limit(config));
        delete.execute(pool).await.map_err(CleanupError::DirectorySignIns)?;
    }
    Ok(report)
}

/// One delete statement on `table`; returns how many rows it removed.
async fn delete_batch(
    pool: &PgPool,
    table: Table,
    config: &CleanupConfig,
) -> Result<u64, sqlx::Error> {
    let limit = batch_limit(config);
    let query = match table {
        Table::IdempotencyKeys => sqlx::query_scalar(DELETE_EXPIRED_KEYS).bind(limit),
        Table::RateLimitWindows => {
            sqlx::query_scalar(DELETE_OLD_WINDOWS).bind(limit).bind(retention_secs(config))
        }
    };
    let deleted: i64 = query.fetch_one(pool).await?;
    Ok(u64::try_from(deleted).unwrap_or(0))
}

/// The batch size as the functions take it: [`CleanupConfig::effective_batch_size`], which
/// is never above `i32::MAX`.
fn batch_limit(config: &CleanupConfig) -> i32 {
    i32::try_from(config.effective_batch_size()).unwrap_or(i32::MAX)
}

/// The rate-limit retention in whole seconds, as the statement binds it: never less than a
/// window plus the grace period ([`CleanupConfig::effective_rate_limit_retention`]).
fn retention_secs(config: &CleanupConfig) -> i64 {
    i64::try_from(config.effective_rate_limit_retention().as_secs()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// The tables a run cleans when its statements delete `deleted` rows in turn and the job is
    /// stopped once `stop_after` statements have started.
    fn statements(config: &CleanupConfig, deleted: &[u64], stop_after: usize) -> Vec<Table> {
        let mut plan = RunPlan::new(config);
        let mut tables = Vec::new();
        let mut counts = deleted.iter();
        while let Some(table) = plan.next(tables.len() >= stop_after) {
            tables.push(table);
            plan.record(counts.next().copied().unwrap_or(0));
        }
        tables
    }

    fn small() -> CleanupConfig {
        CleanupConfig { batch_size: 2, max_batches: 3, ..CleanupConfig::default() }
    }

    #[test]
    fn full_batches_continue_and_a_short_one_moves_to_the_next_table() {
        use Table::{IdempotencyKeys as Keys, RateLimitWindows as Windows};
        let tables = statements(&small(), &[2, 2, 1, 2, 0], usize::MAX);
        assert_eq!(tables, [Keys, Keys, Keys, Windows, Windows]);
    }

    #[test]
    fn a_table_gets_at_most_its_batches_per_run() {
        use Table::{IdempotencyKeys as Keys, RateLimitWindows as Windows};
        let tables = statements(&small(), &[2; 6], usize::MAX);
        assert_eq!(tables, [Keys, Keys, Keys, Windows, Windows, Windows]);
    }

    #[test]
    fn a_stop_lets_no_further_statement_start_not_even_on_the_second_table() {
        // Stopped while the first statement runs: nothing follows it.
        assert_eq!(statements(&small(), &[2, 2, 2], 1), [Table::IdempotencyKeys]);
        // Stopped while the last key statement runs: the windows are not started.
        let tables = statements(&small(), &[2, 1], 2);
        assert_eq!(tables, [Table::IdempotencyKeys, Table::IdempotencyKeys]);
        // A stop known before the run's first statement does not keep it from running: the
        // job checks for a stop before it starts a run.
        assert_eq!(statements(&small(), &[0, 0], 0), [Table::IdempotencyKeys]);
    }

    #[test]
    fn deleted_rows_are_counted_per_table() {
        let mut report = CleanupReport::default();
        report.add(Table::IdempotencyKeys, 2);
        report.add(Table::IdempotencyKeys, 1);
        report.add(Table::RateLimitWindows, u64::MAX);
        report.add(Table::RateLimitWindows, 1);
        assert_eq!(report, CleanupReport { keys: 3, windows: u64::MAX });
    }

    #[test]
    fn the_batch_size_is_bound_between_one_and_the_functions_cap() {
        let config = |batch_size| CleanupConfig { batch_size, ..CleanupConfig::default() };
        assert_eq!(batch_limit(&config(0)), 1);
        assert_eq!(batch_limit(&config(1000)), 1000);
        assert_eq!(batch_limit(&config(u32::MAX)), 10_000);
    }

    #[test]
    fn the_retention_is_bound_in_seconds_and_never_overflows() {
        let config = CleanupConfig::default();
        assert_eq!(retention_secs(&config), 3600);
        let none = CleanupConfig { rate_limit_retention: Duration::ZERO, ..config.clone() };
        assert_eq!(retention_secs(&none), 660);
        let forever = CleanupConfig { rate_limit_retention: Duration::MAX, ..config };
        assert_eq!(retention_secs(&forever), i64::MAX);
    }

    #[test]
    fn only_a_closed_pool_ends_the_job() {
        assert!(CleanupError::IdempotencyKeys(sqlx::Error::PoolClosed).is_pool_closed());
        assert!(!CleanupError::RateLimitWindows(sqlx::Error::PoolTimedOut).is_pool_closed());
    }
}
