// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with an email and a password ([`crate::AuthService::sign_in`]), and the record of
//! attempts the limits are counted from, which a wrong current password joins
//! ([`crate::AuthService::record_failed_password_check`]).

mod attempts;
mod flow;
mod password_check;
mod recheck;

pub use flow::SignIn;

pub(crate) use attempts::account_lock;
