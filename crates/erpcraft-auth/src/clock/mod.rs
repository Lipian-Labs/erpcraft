// SPDX-License-Identifier: AGPL-3.0-only
//! Time for sign-in: [`Timestamp`] and the [`Clock`] the service reads it from.

mod source;
mod timestamp;

pub use source::{Clock, SystemClock};
pub use timestamp::Timestamp;
