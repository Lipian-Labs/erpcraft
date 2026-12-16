// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with an email and a password ([`crate::AuthService::sign_in`]), the record of
//! attempts the limits are counted from, and the current password of users changing their own,
//! checked as a sign-in checks a password ([`crate::AuthService::check_current_password`]).

mod attempts;
mod flow;
mod password_check;
mod pending;
mod recheck;

pub(crate) use attempts::{
    Attempt, Outcome, limit_refusal, lock, lock_address, record, under_way_since, wrong_code_lock,
};
pub use flow::SignIn;
pub use password_check::{CurrentPassword, PasswordCheck, VerifiedPassword};
pub use pending::PendingRefusal;
pub(crate) use recheck::lock_user;
