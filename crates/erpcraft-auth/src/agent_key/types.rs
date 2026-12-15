// SPDX-License-Identifier: AGPL-3.0-only
//! What the agent key methods take and give. Only [`NewAgentKey`] holds a key's text, and its
//! `Debug` prints none of it; none holds a hash.

use crate::clock::Timestamp;
use crate::ids::{AgentKeyId, UserId};
use crate::token::IssuedToken;

/// The agent key a request came through, once authenticated: what the server keeps with the
/// request next to its [`crate::Principal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentKey {
    /// The key, for the audit rows of what it changes.
    pub id: AgentKeyId,
    /// Whether the agent may change anything, or only read.
    pub may_write: bool,
}

/// How a new agent key is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentKeyOptions<'a> {
    /// What people tell the key by; trimmed.
    pub label: &'a str,
    /// Whether the agent may change anything. Fixed for the life of the key.
    pub may_write: bool,
}

/// A key just made: its id (to revoke it) and its text, shown here once and never again.
#[derive(Debug)]
pub struct NewAgentKey {
    /// The key's id within its tenant.
    pub id: AgentKeyId,
    /// The key itself, to hand to the agent's host.
    pub key: IssuedToken,
}

/// A key as a listing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAgentKey {
    /// The key's id within its tenant.
    pub id: AgentKeyId,
    /// The user it acts as.
    pub user: UserId,
    /// That user's email, as stored.
    pub email: String,
    /// What people tell the key by.
    pub label: String,
    /// Whether the agent may change anything.
    pub may_write: bool,
    /// When it was made.
    pub created: Timestamp,
    /// When it was revoked; `None` while it may be used.
    pub revoked: Option<Timestamp>,
}

/// What revoking a key found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedAgentKey {
    /// The user the key acted as.
    pub user: UserId,
    /// What people tell the key by.
    pub label: String,
    /// `false` when it was revoked before, and nothing was written.
    pub changed: bool,
}
