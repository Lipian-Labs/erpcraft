// SPDX-License-Identifier: AGPL-3.0-only
//! Agent keys: what an AI agent signs in with at the MCP endpoint. Creating, revoking, listing
//! and authenticating them (on [`crate::AuthService`]).

mod store;
mod types;

pub use types::{AgentKey, AgentKeyOptions, NewAgentKey, RevokedAgentKey, StoredAgentKey};
