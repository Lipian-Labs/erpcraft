// SPDX-License-Identifier: AGPL-3.0-only
//! The clean-up job: a background task that deletes expired idempotency keys and old
//! rate-limit windows on an interval, in bounded batches, as the application role, through the
//! two functions of erpcraft-db's `20261218090000_api_cleanup_functions.sql`.

mod job;
mod sweep;

pub(crate) use job::CleanupJob;
pub use sweep::{CleanupError, CleanupReport, run_cleanup};
