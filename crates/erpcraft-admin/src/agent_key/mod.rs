// SPDX-License-Identifier: AGPL-3.0-only
//! `agent-key create`, `agent-key list` and `agent-key revoke`: the keys AI agents sign in with.

mod report;
mod store;

pub(crate) use report::run;
pub use store::{MadeAgentKey, RevokedKey, create_agent_key, list_agent_keys, revoke_agent_key};
