// SPDX-License-Identifier: AGPL-3.0-only
//! API keys: creating, revoking and authenticating them (on [`crate::AuthService`]), and the
//! checks they share with agent keys (`crate::agent_key`).

mod check;
mod store;

pub(crate) use check::{KeyState, ensure_usable, key_label, presented_hash};
pub use store::NewApiKey;
