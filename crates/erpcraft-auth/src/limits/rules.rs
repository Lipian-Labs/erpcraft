// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/auth.py, LoginAttemptTracker),
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! When sign-in is refused for too many failures: pure functions of counts and times.
//!
//! Frappe's `LoginAttemptTracker` refuses a key (a user, or an address) once it has more than
//! a set number of consecutive failures within the lock interval counted from the first of them,
//! and a success clears the count. The same rule here, with the failures kept in a table instead
//! of Redis: the service counts the failures in the window (for an account, only those after its
//! last success) and asks [`FailureLimit::check`]. The refusal lasts until the oldest failure
//! counted leaves the window.
//!
//! Two limits apply to every sign-in:
//! - [`ACCOUNT_LOCKOUT`], per email typed, whether or not a user has it, so that a locked
//!   account tells nobody the email exists;
//! - [`ADDRESS_RATE_LIMIT`], per client address, against one address trying many emails.
//!
//! A wrong second-factor code counts as a failure in both. On top, [`WRONG_CODE_LIMIT`] holds per
//! user: its wrong codes of the last day, which no success clears, refuse further codes from the
//! authenticator app until the oldest leaves the window. Somebody who knows the password could
//! otherwise try a few codes every quarter of an hour without end; a code is one in a million,
//! with three accepted at any time. Recovery codes are still taken then: 80 random bits can't be
//! guessed, and the ordinary limits hold for them.
//!
//! The time is always an argument; nothing here reads a clock.

use std::time::Duration;

use crate::clock::Timestamp;

/// Failed sign-ins for one email, after its last success, that lock it.
pub const ACCOUNT_MAX_FAILURES: u32 = 5;

/// The window an account's failures are counted in, and so the longest a lock lasts.
pub const ACCOUNT_FAILURE_WINDOW: Duration = Duration::from_mins(15);

/// Failed sign-ins from one address that make it wait. Higher than the account limit, because
/// a whole office can share an address.
pub const ADDRESS_MAX_FAILURES: u32 = 20;

/// The window an address's failures are counted in.
pub const ADDRESS_FAILURE_WINDOW: Duration = Duration::from_mins(15);

/// Wrong second-factor codes for one user within [`WRONG_CODE_WINDOW`] that refuse further codes
/// from the authenticator app.
pub const WRONG_CODE_MAX_FAILURES: u32 = 10;

/// The window a user's wrong codes are counted in.
pub const WRONG_CODE_WINDOW: Duration = Duration::from_hours(24);

/// The account lockout.
pub const ACCOUNT_LOCKOUT: FailureLimit =
    FailureLimit { max_failures: ACCOUNT_MAX_FAILURES, window: ACCOUNT_FAILURE_WINDOW };

/// The per-address rate limit.
pub const ADDRESS_RATE_LIMIT: FailureLimit =
    FailureLimit { max_failures: ADDRESS_MAX_FAILURES, window: ADDRESS_FAILURE_WINDOW };

/// The limit on a user's wrong second-factor codes.
pub const WRONG_CODE_LIMIT: FailureLimit =
    FailureLimit { max_failures: WRONG_CODE_MAX_FAILURES, window: WRONG_CODE_WINDOW };

/// At most `max_failures` failures within any `window`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailureLimit {
    /// Failures in the window that refuse the next attempt.
    pub max_failures: u32,
    /// How far back failures count.
    pub window: Duration,
}

/// The failures counted in a limit's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RecentFailures {
    /// How many.
    pub count: u32,
    /// When the oldest of them happened; `None` when there are none.
    pub oldest: Option<Timestamp>,
}

impl FailureLimit {
    /// Failures after this time count at `now`; `None` if the window reaches before the first
    /// representable time, when every failure counts.
    pub fn window_start(&self, now: Timestamp) -> Option<Timestamp> {
        now.checked_sub(self.window)
    }

    /// `Ok` if an attempt may go ahead at `now` after `recent` failures in the window;
    /// otherwise the time the refusal ends.
    ///
    /// # Errors
    /// The time the next attempt may be made, when the limit is reached.
    pub fn check(&self, recent: RecentFailures, now: Timestamp) -> Result<(), Timestamp> {
        if recent.count < self.max_failures {
            return Ok(());
        }
        // No oldest time means no failures were counted, whatever the count says.
        let Some(oldest) = recent.oldest else {
            return Ok(());
        };
        match oldest.checked_add(self.window) {
            Some(retry_at) if retry_at > now => Err(retry_at),
            Some(_) => Ok(()),
            // A window ending past the last representable time never ends.
            None => Err(Timestamp::from_unix_micros(i64::MAX)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minutes: u64) -> Timestamp {
        Timestamp::UNIX_EPOCH.checked_add(Duration::from_mins(minutes)).unwrap()
    }

    fn failures(count: u32, oldest_minute: u64) -> RecentFailures {
        RecentFailures { count, oldest: Some(at(oldest_minute)) }
    }

    #[test]
    fn fewer_failures_than_the_limit_go_ahead() {
        let recent = failures(ACCOUNT_MAX_FAILURES - 1, 100);
        assert_eq!(ACCOUNT_LOCKOUT.check(recent, at(101)), Ok(()));
    }

    #[test]
    fn reaching_the_limit_locks_until_the_oldest_failure_leaves_the_window() {
        let recent = failures(ACCOUNT_MAX_FAILURES, 100);
        assert_eq!(ACCOUNT_LOCKOUT.check(recent, at(101)), Err(at(115)));
        assert_eq!(ACCOUNT_LOCKOUT.check(recent, at(114)), Err(at(115)));
    }

    #[test]
    fn the_lock_ends_when_the_window_has_passed() {
        let recent = failures(ACCOUNT_MAX_FAILURES, 100);
        assert_eq!(ACCOUNT_LOCKOUT.check(recent, at(115)), Ok(()));
    }

    #[test]
    fn no_failures_never_refuse() {
        assert_eq!(ACCOUNT_LOCKOUT.check(RecentFailures::default(), at(0)), Ok(()));
        let no_oldest = RecentFailures { count: ACCOUNT_MAX_FAILURES, oldest: None };
        assert_eq!(ACCOUNT_LOCKOUT.check(no_oldest, at(0)), Ok(()));
    }

    #[test]
    fn an_address_may_fail_more_often_than_an_account() {
        let recent = failures(ACCOUNT_MAX_FAILURES, 100);
        assert_eq!(ADDRESS_RATE_LIMIT.check(recent, at(101)), Ok(()));
        let recent = failures(ADDRESS_MAX_FAILURES, 100);
        assert_eq!(ADDRESS_RATE_LIMIT.check(recent, at(101)), Err(at(115)));
    }

    #[test]
    fn ten_wrong_codes_refuse_codes_for_a_day_from_the_first() {
        let recent = failures(WRONG_CODE_MAX_FAILURES - 1, 100);
        assert_eq!(WRONG_CODE_LIMIT.check(recent, at(101)), Ok(()));
        let recent = failures(WRONG_CODE_MAX_FAILURES, 100);
        let a_day_later = at(100 + 24 * 60);
        assert_eq!(WRONG_CODE_LIMIT.check(recent, at(101)), Err(a_day_later));
        assert_eq!(WRONG_CODE_LIMIT.check(recent, a_day_later), Ok(()));
    }

    #[test]
    fn the_window_starts_one_window_before_now() {
        assert_eq!(ACCOUNT_LOCKOUT.window_start(at(100)), Some(at(85)));
        let earliest = Timestamp::from_unix_micros(i64::MIN);
        assert_eq!(ACCOUNT_LOCKOUT.window_start(earliest), None);
    }

    #[test]
    fn a_window_past_the_end_of_time_never_ends() {
        let recent = RecentFailures {
            count: ACCOUNT_MAX_FAILURES,
            oldest: Some(Timestamp::from_unix_micros(i64::MAX)),
        };
        assert!(ACCOUNT_LOCKOUT.check(recent, at(0)).is_err());
    }
}
