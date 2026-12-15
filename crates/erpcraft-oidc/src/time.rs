// SPDX-License-Identifier: AGPL-3.0-only
//! [`UnixTime`]: the time as the caller reads it, in whole seconds, the unit of a token's times.

/// How far a time may lie behind one already recorded and still count as the same moment: two
/// callers that read the clock before waiting for one another can finish in the other order. A
/// clock set back further than this makes what was recorded count as old, not as fresh for ever.
const BACKWARDS_TOLERANCE_SECS: i64 = 60;

/// Seconds since 1970-01-01T00:00:00Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixTime(i64);

impl UnixTime {
    /// The time `seconds` after the Unix epoch (before it, if negative).
    pub const fn from_secs(seconds: i64) -> Self {
        Self(seconds)
    }

    /// Seconds since the Unix epoch.
    pub const fn as_secs(self) -> i64 {
        self.0
    }

    /// Whether less than `seconds` have passed since `earlier`.
    pub(crate) fn is_within(self, seconds: i64, earlier: Self) -> bool {
        let age = self.0.saturating_sub(earlier.0);
        age < seconds && age >= BACKWARDS_TOLERANCE_SECS.saturating_neg()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_within_until_its_seconds_have_passed() {
        let then = UnixTime::from_secs(1_000);
        assert!(UnixTime::from_secs(1_000).is_within(60, then));
        assert!(UnixTime::from_secs(1_059).is_within(60, then));
        assert!(!UnixTime::from_secs(1_060).is_within(60, then));
    }

    #[test]
    fn a_clock_set_far_back_does_not_keep_anything_fresh() {
        let then = UnixTime::from_secs(1_000);
        assert!(UnixTime::from_secs(999).is_within(60, then));
        assert!(!UnixTime::from_secs(900).is_within(60, then));
        assert!(!UnixTime::from_secs(i64::MIN).is_within(60, UnixTime::from_secs(i64::MAX)));
    }
}
