// SPDX-License-Identifier: AGPL-3.0-only
//! The shell driven through its public seam only (`dispatch`, `handle`, `snapshot`), with no
//! window, no network and no clock: whole flows, compared with snapshots and effects written by
//! hand.

// Marks the whole crate as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod changes;
mod directory;
mod feed;
mod form;
mod links;
mod navigation;
mod provider;
mod recovery;
mod sign_in;
mod support;
mod two_factor;
mod two_factor_account;
mod two_factor_account_moved;
mod two_factor_account_safety;
mod two_factor_required;
mod two_factor_setup_proof;
mod writes;
