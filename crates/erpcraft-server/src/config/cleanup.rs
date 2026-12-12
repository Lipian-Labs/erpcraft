// SPDX-License-Identifier: AGPL-3.0-only
//! [`CleanupConfig`]: how often the clean-up job deletes expired idempotency keys and old
//! rate-limit windows, and how much one statement deletes; and the environment variables that
//! set them.

use std::num::NonZeroU32;
use std::time::Duration;

use super::env::SettingsError;
use crate::rate_limit::WINDOW_SECS;

/// How long the clean-up job waits between runs (and before its first).
pub const DEFAULT_CLEANUP_INTERVAL: Duration = Duration::from_mins(5);

/// Rows one delete statement removes at most, so no statement holds many row locks for long.
pub const DEFAULT_CLEANUP_BATCH_SIZE: u32 = 1000;

/// The most rows one delete statement removes whatever is configured: erpcraft-db's clean-up
/// functions cap the batch they are asked for at the same number, so a larger
/// [`CleanupConfig::batch_size`] is lowered to it here rather than silently cut there.
pub const MAX_CLEANUP_BATCH_SIZE: u32 = 10_000;

/// Delete statements per table in one run at most; what is left waits for the next run, so a
/// run that finds a large backlog ends instead of holding a connection.
pub const DEFAULT_CLEANUP_MAX_BATCHES: u32 = 100;

/// How long a rate-limit window's counter is kept after the window starts. A window lasts a
/// minute; the hour is a margin.
pub const DEFAULT_RATE_LIMIT_RETENTION: Duration = Duration::from_hours(1);

/// How long after a window ends its counter is still kept at the least. A request's counting
/// statement picks its window from the time it starts, and may reach the row up to a
/// `statement_timeout` (20 s by default) later; were the window deleted by then, it would
/// recreate it with a count of one. Ten minutes leaves a wide margin.
pub const RATE_LIMIT_GRACE: Duration = Duration::from_mins(10);

/// The shortest rate-limit retention the clean-up uses: one window's length plus
/// [`RATE_LIMIT_GRACE`], 660 seconds, so no window a request may still be counting in is
/// deleted. A shorter [`CleanupConfig::rate_limit_retention`] is raised to it, and erpcraft-db's
/// `api_delete_old_rate_limit_windows` raises what it is passed to the same 660 seconds.
pub const MIN_RATE_LIMIT_RETENTION: Duration =
    Duration::from_secs(WINDOW_SECS.unsigned_abs().saturating_add(RATE_LIMIT_GRACE.as_secs()));

/// The interval, in whole seconds.
const INTERVAL_SECS: &str = "ERPCRAFT_CLEANUP_INTERVAL_SECS";
/// The batch size, in rows.
const BATCH_SIZE: &str = "ERPCRAFT_CLEANUP_BATCH_SIZE";

/// The clean-up job's timings and sizes. `CleanupConfig::default()` is what production runs;
/// tests shorten the interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupConfig {
    /// See [`DEFAULT_CLEANUP_INTERVAL`].
    pub interval: Duration,
    /// See [`DEFAULT_CLEANUP_BATCH_SIZE`]; at least 1 and at most [`MAX_CLEANUP_BATCH_SIZE`]
    /// are used ([`CleanupConfig::effective_batch_size`]).
    pub batch_size: u32,
    /// See [`DEFAULT_CLEANUP_MAX_BATCHES`]; at least 1 is used.
    pub max_batches: u32,
    /// See [`DEFAULT_RATE_LIMIT_RETENTION`]; at least [`MIN_RATE_LIMIT_RETENTION`] is used
    /// ([`CleanupConfig::effective_rate_limit_retention`]).
    pub rate_limit_retention: Duration,
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_CLEANUP_INTERVAL,
            batch_size: DEFAULT_CLEANUP_BATCH_SIZE,
            max_batches: DEFAULT_CLEANUP_MAX_BATCHES,
            rate_limit_retention: DEFAULT_RATE_LIMIT_RETENTION,
        }
    }
}

impl CleanupConfig {
    /// The batch size the clean-up uses: [`CleanupConfig::batch_size`], raised to 1 or lowered
    /// to [`MAX_CLEANUP_BATCH_SIZE`].
    #[must_use]
    pub fn effective_batch_size(&self) -> u32 {
        self.batch_size.clamp(1, MAX_CLEANUP_BATCH_SIZE)
    }

    /// The rate-limit retention the clean-up uses: [`CleanupConfig::rate_limit_retention`], or
    /// [`MIN_RATE_LIMIT_RETENTION`] if that is shorter, so no setting deletes a window still
    /// counting requests.
    #[must_use]
    pub fn effective_rate_limit_retention(&self) -> Duration {
        self.rate_limit_retention.max(MIN_RATE_LIMIT_RETENTION)
    }

    /// Sets the fields the environment names (`ERPCRAFT_CLEANUP_*`, read through `lookup`,
    /// which gives a variable's value by name); the rest stay as they are.
    ///
    /// # Errors
    /// [`SettingsError::Invalid`] naming the variable at fault (every value must be a whole
    /// number above zero). The value is never repeated.
    pub fn read_env(
        &mut self,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(), SettingsError> {
        if let Some(secs) = positive(&lookup, INTERVAL_SECS)? {
            self.interval = Duration::from_secs(u64::from(secs));
        }
        if let Some(rows) = positive(&lookup, BATCH_SIZE)? {
            self.batch_size = rows;
        }
        Ok(())
    }
}

/// The variable `name` as a whole number above zero, if it is set.
fn positive(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &'static str,
) -> Result<Option<u32>, SettingsError> {
    lookup(name)
        .map(|text| {
            let parsed = text.trim().parse::<NonZeroU32>().ok();
            parsed.map(NonZeroU32::get).ok_or(SettingsError::Invalid(name))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn read(pairs: &[(&str, &str)]) -> Result<CleanupConfig, SettingsError> {
        let map: HashMap<String, String> =
            pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        let mut config = CleanupConfig::default();
        config.read_env(|name: &str| map.get(name).cloned())?;
        Ok(config)
    }

    #[test]
    fn the_defaults_hold_without_variables() {
        let config = read(&[]).unwrap();
        assert_eq!(config, CleanupConfig::default());
        assert_eq!(config.interval, Duration::from_secs(300));
        assert_eq!((config.batch_size, config.max_batches), (1000, 100));
        assert_eq!(config.rate_limit_retention, Duration::from_secs(3600));
    }

    #[test]
    fn a_retention_shorter_than_a_window_and_the_grace_is_raised_to_them() {
        let with = |rate_limit_retention| CleanupConfig {
            rate_limit_retention,
            ..CleanupConfig::default()
        };
        let floor = Duration::from_secs(660);
        assert_eq!(MIN_RATE_LIMIT_RETENTION, floor);
        let short = [Duration::ZERO, Duration::from_secs(60), Duration::from_millis(659_999)];
        for retention in short {
            assert_eq!(with(retention).effective_rate_limit_retention(), floor);
        }
        let hour = Duration::from_secs(3600);
        assert_eq!(with(floor).effective_rate_limit_retention(), floor);
        assert_eq!(with(hour).effective_rate_limit_retention(), hour);
    }

    #[test]
    fn a_batch_size_is_kept_between_one_and_the_maximum() {
        let with = |batch_size| CleanupConfig { batch_size, ..CleanupConfig::default() };
        assert_eq!(MAX_CLEANUP_BATCH_SIZE, 10_000);
        assert_eq!(with(0).effective_batch_size(), 1);
        assert_eq!(with(1000).effective_batch_size(), 1000);
        assert_eq!(with(10_000).effective_batch_size(), 10_000);
        assert_eq!(with(10_001).effective_batch_size(), 10_000);
        assert_eq!(with(u32::MAX).effective_batch_size(), 10_000);
    }

    #[test]
    fn the_database_functions_cap_a_batch_at_the_same_maximum() {
        let migration = include_str!(
            "../../../erpcraft-db/migrations/20261218090000_api_cleanup_functions.sql"
        );
        let cap = format!("LIMIT least(greatest(batch_size, 1), {MAX_CLEANUP_BATCH_SIZE})");
        assert_eq!(migration.matches(&cap).count(), 2, "both functions cap at the maximum");
    }

    #[test]
    fn the_database_function_raises_a_short_retention_to_the_same_floor() {
        let migration = include_str!(
            "../../../erpcraft-db/migrations/20261218090000_api_cleanup_functions.sql"
        );
        let secs = MIN_RATE_LIMIT_RETENTION.as_secs();
        let floor = format!("greatest(retention_secs, {secs})");
        assert!(migration.contains(&floor), "the migration's floor is not {secs} s");
    }

    #[test]
    fn each_variable_is_read_and_checked() {
        let config = read(&[(INTERVAL_SECS, "60"), (BATCH_SIZE, "50")]).unwrap();
        assert_eq!((config.interval, config.batch_size), (Duration::from_secs(60), 50));
        for name in [INTERVAL_SECS, BATCH_SIZE] {
            assert_eq!(read(&[(name, "0")]).unwrap_err(), SettingsError::Invalid(name));
            assert_eq!(read(&[(name, "soon")]).unwrap_err(), SettingsError::Invalid(name));
        }
    }
}
