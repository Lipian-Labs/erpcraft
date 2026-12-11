// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py, frappe/core/doctype/role/role.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! The standard roles, and [`UserRoles`]: the roles a user acts with (a port of Frappe's
//! `get_roles`).
//!
//! - `All` is given to every enabled user without being stored, as Frappe adds `ALL_USER_ROLE`
//!   to every signed-in user's roles (and leaves its automatic roles out of Has Role).
//! - Frappe's other automatic roles are left out: `Guest` (ERPCraft has no signed-out access),
//!   `Administrator` (no user stands above the rules: see the `decide` module) and `Desk User`
//!   (every ERPCraft user is staff until portal users arrive in Phase 10).
//! - A disabled role grants nothing: Frappe deletes its Has Role rows (`Role.disable_role`);
//!   ERPCraft keeps them and drops the role here.
//! - A disabled user has no roles at all, not even `All`, so every decision refuses them.

use std::collections::BTreeSet;

/// The role every enabled user has (Frappe's `ALL_USER_ROLE`).
pub const ALL_ROLE: &str = "All";

/// The role that manages the platform (users, roles, rules); every platform record type gives it
/// its rules.
pub const SYSTEM_MANAGER_ROLE: &str = "System Manager";

/// The roles every tenant has, which cannot be disabled, renamed or deleted (Frappe's
/// `STANDARD_ROLES`, less the automatic roles ERPCraft leaves out).
pub const STANDARD_ROLES: [&str; 2] = [SYSTEM_MANAGER_ROLE, ALL_ROLE];

/// A role given to a user, as stored: its name and whether the role is disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignedRole {
    /// The role's name.
    pub name: String,
    /// The role is disabled.
    pub disabled: bool,
}

/// The roles a user acts with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UserRoles(BTreeSet<String>);

impl UserRoles {
    /// The roles of a user who is enabled or not and has been given `assigned`: none for a
    /// disabled user; otherwise every assigned role that is not disabled, and `All`.
    pub fn new(user_enabled: bool, assigned: impl IntoIterator<Item = AssignedRole>) -> Self {
        if !user_enabled {
            return Self::none();
        }
        let mut roles: BTreeSet<String> =
            assigned.into_iter().filter(|role| !role.disabled).map(|role| role.name).collect();
        roles.insert(ALL_ROLE.to_owned());
        Self(roles)
    }

    /// No roles: what an unknown or disabled user acts with.
    pub fn none() -> Self {
        Self(BTreeSet::new())
    }

    /// `true` if the user has role `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    /// `true` if the user has no roles at all.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The roles, sorted.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assigned(name: &str, disabled: bool) -> AssignedRole {
        AssignedRole { name: name.to_owned(), disabled }
    }

    #[test]
    fn an_enabled_user_has_their_enabled_roles_and_all() {
        let roles = UserRoles::new(true, [assigned("Sales User", false), assigned("Old", true)]);
        assert_eq!(roles.iter().collect::<Vec<_>>(), ["All", "Sales User"]);
    }

    #[test]
    fn a_disabled_user_has_no_roles_not_even_all() {
        let roles = UserRoles::new(false, [assigned(SYSTEM_MANAGER_ROLE, false)]);
        assert!(roles.is_empty());
        assert!(!roles.contains(ALL_ROLE));
    }

    #[test]
    fn a_disabled_role_is_dropped() {
        let roles = UserRoles::new(true, [assigned(SYSTEM_MANAGER_ROLE, true)]);
        assert!(!roles.contains(SYSTEM_MANAGER_ROLE));
    }
}
