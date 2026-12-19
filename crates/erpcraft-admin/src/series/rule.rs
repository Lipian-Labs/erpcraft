// SPDX-License-Identifier: AGPL-3.0-only
//! The rule of `series set`: a counter never moves back to a number already used.
//!
//! A counter (`numbering_series.current`) is the last number its series gave out. Numbers are
//! given out only by `numbering_series_next`, one at a time, in the transaction that inserts the
//! record, and a transaction that rolls back gives its number back (erpcraft-db's
//! `migrations/20261213090000_numbering_series.sql`). So every number from 1 to the counter has
//! gone to a record that was committed: "used" means at most the counter. A record may have been
//! deleted since, but its number was used all the same, and handing it out again would give two
//! documents one number over time, which gap-free numbering is there to prevent.
//!
//! So the next number asked for may be the counter's next (nothing changes, and a second run of
//! the same command is that case) or any later one (the numbers between are skipped for good); it
//! may never be one at or below the counter. Frappe lets a counter be set lower; this rule is
//! stricter on purpose, and the record names themselves are not read to allow it: the counter
//! table does not say which record types name from a pattern, several may share one, and a
//! pattern's `{field}` and `ABBR` parts make names that can't be told from another pattern's by
//! their text alone.

/// The number the next record named from a series gets: from 1 to `i64::MAX`, what the
/// counter's `BIGINT` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextNumber(i64);

impl NextNumber {
    /// `number` as a next number, if it is 1 or more.
    #[must_use]
    pub fn new(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The number itself.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }

    /// What the counter holds once set to give this number next: the one before it.
    #[must_use]
    pub const fn last_given(self) -> i64 {
        // At least 1, so this never saturates.
        self.0.saturating_sub(1)
    }
}

/// What setting a counter to give a number next does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterMove {
    /// The counter gives that number next already: nothing to write.
    Unchanged,
    /// The counter moves forward.
    Forward {
        /// The last number given out until now.
        from: i64,
        /// The last number given out once set.
        to: i64,
    },
}

/// The next number asked for is at or below one the counter gave out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BelowUsed {
    /// The last number the counter gave out.
    pub last_given: i64,
}

/// What setting a counter whose last number given out is `current` to give `next` next does.
///
/// # Errors
/// [`BelowUsed`] when `next` is at or below `current`: that number was given out.
pub fn plan_move(current: i64, next: NextNumber) -> Result<CounterMove, BelowUsed> {
    let to = next.last_given();
    if to < current {
        return Err(BelowUsed { last_given: current });
    }
    if to == current {
        return Ok(CounterMove::Unchanged);
    }
    Ok(CounterMove::Forward { from: current, to })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(number: i64) -> NextNumber {
        NextNumber::new(number).expect("a next number")
    }

    #[test]
    fn a_next_number_is_one_or_more() {
        for number in [0, -1, i64::MIN] {
            assert_eq!(NextNumber::new(number), None, "{number}");
        }
        assert_eq!(next(1).last_given(), 0);
        assert_eq!(next(42).get(), 42);
        assert_eq!(next(i64::MAX).last_given(), i64::MAX - 1);
    }

    #[test]
    fn a_counter_moves_forward_past_the_numbers_skipped() {
        assert_eq!(plan_move(41, next(1_000)), Ok(CounterMove::Forward { from: 41, to: 999 }));
        assert_eq!(plan_move(41, next(43)), Ok(CounterMove::Forward { from: 41, to: 42 }));
        assert_eq!(plan_move(0, next(2)), Ok(CounterMove::Forward { from: 0, to: 1 }));
        let largest = plan_move(0, next(i64::MAX));
        assert_eq!(largest, Ok(CounterMove::Forward { from: 0, to: i64::MAX - 1 }));
    }

    #[test]
    fn the_counters_own_next_number_changes_nothing() {
        assert_eq!(plan_move(41, next(42)), Ok(CounterMove::Unchanged));
        assert_eq!(plan_move(0, next(1)), Ok(CounterMove::Unchanged));
    }

    #[test]
    fn a_number_already_given_out_is_refused() {
        for asked in [1, 2, 40, 41] {
            assert_eq!(plan_move(41, next(asked)), Err(BelowUsed { last_given: 41 }), "{asked}");
        }
        // A counter at its largest has no next number to give, so every one is refused.
        assert_eq!(plan_move(i64::MAX, next(i64::MAX)), Err(BelowUsed { last_given: i64::MAX }));
    }
}
