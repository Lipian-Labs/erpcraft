// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's ledger kernel: the pure posting rules every other crate goes through.
//!
//! No I/O, no allocation-heavy code and no floating point, so the rules can be proven with Verus
//! and built for `wasm32`. Nothing writes to the ledger except through this crate. See
//! `docs/plan.md`, "How we prove the books are right", and `erpcraft-spec/` for the Lean model
//! whose theorems the `ensures` clauses here carry, under the same names.
#![no_std]
// Verus proves every index in bounds and every arithmetic step free of overflow, so the
// workspace's lints against indexing and unchecked arithmetic would only duplicate the proofs.
#![allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
// Verified code keeps the forms Verus reasons about directly: `x = x + 1` and explicit range
// comparisons rather than `+=` and `RangeInclusive::contains`.
#![allow(clippy::assign_op_pattern, clippy::manual_range_contains)]

extern crate alloc;

mod allocation;
mod currency;
mod journal;
#[cfg(test)]
mod tests;

pub use allocation::{AllocateError, MAX_PARTS, MAX_WEIGHT_TOTAL, allocate};
pub use currency::{CURRENCIES, Currency, CurrencyError, currency, minor_units};
pub use journal::{MAX_AMOUNT, MAX_POSTINGS, PostError, Posted, Posting, post};
