// SPDX-License-Identifier: AGPL-3.0-only
//! The account lockout and the per-address rate limit on sign-in, as pure rules.

mod rules;

pub use rules::{
    ACCOUNT_FAILURE_WINDOW, ACCOUNT_LOCKOUT, ACCOUNT_MAX_FAILURES, ADDRESS_FAILURE_WINDOW,
    ADDRESS_MAX_FAILURES, ADDRESS_RATE_LIMIT, FailureLimit, RecentFailures,
};
