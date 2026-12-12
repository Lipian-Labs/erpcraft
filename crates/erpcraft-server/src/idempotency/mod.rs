// SPDX-License-Identifier: AGPL-3.0-only
//! Idempotent writes (`docs/plan.md`, "4. Concurrency"): every write names a key, the key is
//! claimed and answered in the write's own transaction, and a retry of the same request gets
//! the stored response back without anything running again.

mod key;
mod store;

pub(crate) use key::{IdempotencyKey, REQUEST_HASH_BYTES, request_hash};
pub use store::REPLAYED_HEADER;
pub(crate) use store::{Claim, Claimed, Reply, claim, is_answered, save};
