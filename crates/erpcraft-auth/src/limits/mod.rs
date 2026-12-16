// SPDX-License-Identifier: AGPL-3.0-only
//! The account lockout, the per-address rate limit on sign-in and the limit on wrong
//! second-factor codes, as pure rules.

mod rules;

pub use rules::{
    ACCOUNT_FAILURE_WINDOW, ACCOUNT_LOCKOUT, ACCOUNT_MAX_FAILURES, ADDRESS_FAILURE_WINDOW,
    ADDRESS_MAX_FAILURES, ADDRESS_RATE_LIMIT, FailureLimit, RecentFailures, WRONG_CODE_LIMIT,
    WRONG_CODE_MAX_FAILURES, WRONG_CODE_WINDOW,
};
