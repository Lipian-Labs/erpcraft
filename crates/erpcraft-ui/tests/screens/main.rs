// SPDX-License-Identifier: AGPL-3.0-only
//! The screens in a headless window: a scripted model gives the snapshot and records the
//! commands and events it gets, a scripted backend records the effects it is handed and answers
//! at once.
//! Each test draws a snapshot, acts as a user would (a click, typing, a key) and checks what
//! reached the model and the backend, or what is drawn. No timing, no network.

// Marks the whole crate as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod directory;
mod fields;
mod forms;
mod lists;
mod provider;
#[path = "../snapshots/mod.rs"]
mod snapshots;
mod support;
mod two_factor;
mod two_factor_account;
