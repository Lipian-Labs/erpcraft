// SPDX-License-Identifier: AGPL-3.0-only
//! The ids sign-in works with, as types of their own so a user id can't be passed for a tenant.
//! Each wraps the record's numeric id (`docs/plan.md`, "Records are keyed by numeric id").

/// A tenant's id (`tenants.id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TenantId(pub i64);

/// A user's id within its tenant (`"user".id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UserId(pub i64);

/// An API key's id within its tenant (`api_keys.id`), used to revoke it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ApiKeyId(pub i64);

/// An agent key's id within its tenant (`agent_keys.id`), used to revoke it and to name it in the
/// audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AgentKeyId(pub i64);

/// Who a valid access token, API key or agent key speaks for. The tenant is the one the caller
/// asked about: a token is only ever found within its own tenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Principal {
    /// The tenant the token belongs to.
    pub tenant_id: TenantId,
    /// The user it speaks for.
    pub user_id: UserId,
}
