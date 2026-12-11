// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/docperm/docperm.json,
// frappe/core/doctype/custom_docperm/custom_docperm.json),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`PermissionRule`]: for one role, what it may do to a record type's records (Frappe's
//! DocPerm row), and [`DefaultPermission`], a rule with the record type it belongs to.
//!
//! Frappe's permission levels (`permlevel`, which gives fields of a higher level to some roles
//! only) are left out: every rule here is level 0, the level that governs whole records.

use serde::{Deserialize, Serialize};

use crate::permissions::kind::PermissionType;
use crate::permissions::set::PermissionSet;

/// What users with one role may do to the records of a record type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRule {
    /// The role, by its name (`System Manager`, `All`, `Accounts Manager`).
    pub role: String,
    /// What the role may do.
    pub permissions: PermissionSet,
    /// Frappe's "If user is the owner": the rule grants its permissions only on records the
    /// user created. Granting `create` is never limited this way: whoever creates a record owns
    /// it.
    #[serde(default)]
    pub if_owner: bool,
}

impl PermissionRule {
    /// A rule granting `permissions` to `role` on every record of the type.
    pub fn new(role: &str, permissions: &[PermissionType]) -> Self {
        Self { role: role.to_owned(), permissions: PermissionSet::of(permissions), if_owner: false }
    }

    /// Limits the rule to the records the user created.
    #[must_use]
    pub fn if_owner(mut self) -> Self {
        self.if_owner = true;
        self
    }
}

/// A record type's default rule, as the platform seeds it for every tenant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DefaultPermission {
    /// The record type the rule governs.
    pub record_type: String,
    /// The rule.
    pub rule: PermissionRule,
}
