// SPDX-License-Identifier: AGPL-3.0-only
//! Two-factor sign-in (part of #23): a code from an authenticator app (TOTP, RFC 6238) or a
//! recovery code, on top of a password or a directory's password. Opt-in per user; it does not
//! apply to API keys, agent keys or sign-in through an OpenID Connect provider, whose own rules
//! hold there.
//!
//! - Pure parts: `key` (the server's key and the secrets derived from it), `totp` (the codes),
//!   `recovery` (recovery codes), `base32`, and the types in `types`.
//! - Over Postgres: `store` (the statements), `check` (the second factor of a sign-in, shared by
//!   the password and the directory sign-ins and by the steps below), `caller` (the person behind
//!   a step, looked at again), `proof` (the password a set-up needs, ERPCraft's or the
//!   directory's), `setup` (turning it on), `manage` (status, new recovery codes,
//!   turning it off, an operator's reset) and `required` (a tenant's rule that requires it: whom
//!   it covers, and the operator's change).
//!
//! There is no challenge token and no half-signed-in state: a sign-in with a right password and no
//! code is refused with [`crate::AuthError::SecondFactorRequired`], and the client sends the whole
//! request again with the code, so every sign-in stays one transaction.

mod base32;
mod caller;
mod check;
mod key;
mod manage;
mod proof;
mod recovery;
mod required;
mod setup;
mod store;
mod totp;
mod types;

pub(crate) use check::{FactorVerdict, check_second_factor, factor_is_on};
pub use key::{TwoFactorKey, TwoFactorKeyError};
pub use proof::SetupProof;
pub use recovery::RecoveryCodes;
pub(crate) use required::coverage;
pub use required::TwoFactorRule;
pub(crate) use types::SessionFactor;
pub use types::{BeginTwoFactor, SecondFactor, TwoFactorSetup, TwoFactorStatus, UseTwoFactor};

use crate::clock::Timestamp;

/// The code an authenticator app given `secret_base32` (as [`TwoFactorSetup::secret_base32`] shows
/// it) shows at `at`, as six digits; `None` for text that is not base32 or a time before 1970. For
/// tests and tools: the server never needs it.
#[must_use]
pub fn two_factor_code(secret_base32: &str, at: Timestamp) -> Option<String> {
    let secret = zeroize::Zeroizing::new(base32::decode(secret_base32)?);
    totp::code_text(&secret, totp::step_at(at)?)
}
