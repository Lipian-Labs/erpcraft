// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with an email and a password ([`crate::AuthService::sign_in`]), and the record of
//! attempts the limits are counted from.

mod attempts;
mod flow;
mod recheck;

pub use flow::SignIn;

pub(crate) use attempts::account_lock;
