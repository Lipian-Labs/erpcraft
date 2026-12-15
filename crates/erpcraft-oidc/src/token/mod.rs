// SPDX-License-Identifier: AGPL-3.0-only
//! The id token: its signature (`signature.rs`), its claims as sent (`claims.rs`), and the checks
//! that turn them into an [`Identity`] (`check.rs`, OpenID Connect Core 1.0, section 3.1.3.7).

mod check;
mod claims;
mod directory;
mod signature;

pub(crate) use check::{Expected, check};
pub use check::{Identity, SubjectSource};
pub(crate) use signature::{read_claims, signing_key};
