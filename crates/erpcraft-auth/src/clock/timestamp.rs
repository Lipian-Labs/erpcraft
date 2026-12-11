// SPDX-License-Identifier: AGPL-3.0-only
//! A point in time as whole microseconds since the Unix epoch: Postgres's `timestamptz`
//! resolution, so a time written and read back is the same value.
//!
//! sqlx is built without `chrono` or `time` in this workspace, so timestamps cross into SQL as
//! `bigint` microseconds and are turned into `timestamptz` there (see `crate::sql`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Microseconds since 1970-01-01T00:00:00Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(i64);

impl Timestamp {
    /// The Unix epoch.
    pub const UNIX_EPOCH: Self = Self(0);

    /// The time `micros` microseconds after the Unix epoch (before it, if negative).
    pub const fn from_unix_micros(micros: i64) -> Self {
        Self(micros)
    }

    /// Microseconds since the Unix epoch.
    pub const fn unix_micros(self) -> i64 {
        self.0
    }

    /// `time` as a timestamp: the epoch for a time before it, the largest timestamp for one too
    /// far ahead to count in microseconds. Both mean a clock that is badly wrong; tokens issued
    /// "in 1970" are simply already expired.
    pub fn from_system_time(time: SystemTime) -> Self {
        let Ok(since_epoch) = time.duration_since(UNIX_EPOCH) else {
            return Self::UNIX_EPOCH;
        };
        Self(i64::try_from(since_epoch.as_micros()).unwrap_or(i64::MAX))
    }

    /// The time `duration` later, or `None` past the last representable microsecond.
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        let micros = i64::try_from(duration.as_micros()).ok()?;
        self.0.checked_add(micros).map(Self)
    }

    /// The time `duration` earlier, or `None` before the first representable microsecond.
    pub fn checked_sub(self, duration: Duration) -> Option<Self> {
        let micros = i64::try_from(duration.as_micros()).ok()?;
        self.0.checked_sub(micros).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_and_subtracting_round_trips() {
        let start = Timestamp::from_unix_micros(1_000_000);
        let later = start.checked_add(Duration::from_secs(1)).unwrap();
        assert_eq!(later.unix_micros(), 2_000_000);
        assert_eq!(later.checked_sub(Duration::from_secs(1)), Some(start));
    }

    #[test]
    fn overflow_is_none_not_a_panic() {
        let end = Timestamp::from_unix_micros(i64::MAX);
        assert_eq!(end.checked_add(Duration::from_micros(1)), None);
        let start = Timestamp::from_unix_micros(i64::MIN);
        assert_eq!(start.checked_sub(Duration::from_micros(1)), None);
        assert_eq!(start.checked_add(Duration::MAX), None);
    }

    #[test]
    fn a_time_before_the_epoch_is_the_epoch() {
        let before = UNIX_EPOCH.checked_sub(Duration::from_secs(1)).unwrap();
        assert_eq!(Timestamp::from_system_time(before), Timestamp::UNIX_EPOCH);
    }
}
