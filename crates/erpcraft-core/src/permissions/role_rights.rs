// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`RoleRights`]: what a user's roles grant on a record type, a port of Frappe's
//! `get_role_permissions`.
//!
//! A rule applies when its role is one of the user's (Frappe also requires `permlevel` 0, the
//! only level ERPCraft has). The user is granted every right any applicable rule grants. A right
//! that only `if_owner` rules grant is granted on the records the user owns only, except
//! `create`: whoever creates a record owns it, so Frappe never limits `create` to owners.

use erpcraft_meta::{PermissionRule, PermissionSet, PermissionType};

use crate::permissions::roles::UserRoles;

/// What the user's roles grant on one record type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RoleRights {
    /// Every right some applicable rule grants.
    pub(crate) granted: PermissionSet,
    /// The granted rights that only `if_owner` rules grant: held on owned records only.
    pub(crate) owner_only: PermissionSet,
}

impl RoleRights {
    /// What `rules` (all of one record type) grant a user with `roles`.
    pub(crate) fn of(roles: &UserRoles, rules: &[PermissionRule]) -> Self {
        let mut granted = PermissionSet::empty();
        let mut without_owner = PermissionSet::empty();
        for rule in rules.iter().filter(|rule| roles.contains(&rule.role)) {
            granted = granted.union(rule.permissions);
            if !rule.if_owner {
                without_owner = without_owner.union(rule.permissions);
            }
        }
        // Frappe: `pvalue and has_if_owner_enabled and not
        // has_permission_without_if_owner_enabled(ptype) and ptype != "create"`.
        let owner_only = granted.difference(without_owner).without(PermissionType::Create);
        Self { granted, owner_only }
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_meta::PermissionType::{Create, Delete, Read, Write};

    use super::*;
    use crate::permissions::roles::AssignedRole;

    fn roles(names: &[&str]) -> UserRoles {
        let assigned =
            names.iter().map(|name| AssignedRole { name: (*name).to_owned(), disabled: false });
        UserRoles::new(true, assigned)
    }

    #[test]
    fn grants_the_union_of_the_users_rules_only() {
        let rules = [
            PermissionRule::new("Clerk", &[Read]),
            PermissionRule::new("Manager", &[Read, Write, Delete]),
        ];
        let rights = RoleRights::of(&roles(&["Clerk"]), &rules);
        assert_eq!(rights.granted, PermissionSet::of(&[Read]));
        assert!(rights.owner_only.is_empty());
    }

    #[test]
    fn rights_only_owner_rules_grant_are_owner_only_but_create_never_is() {
        let rules = [
            PermissionRule::new("All", &[Read]),
            PermissionRule::new("All", &[Read, Write, Create, Delete]).if_owner(),
        ];
        let rights = RoleRights::of(&roles(&[]), &rules);
        assert_eq!(rights.granted, PermissionSet::of(&[Read, Write, Create, Delete]));
        assert_eq!(rights.owner_only, PermissionSet::of(&[Write, Delete]));
    }

    #[test]
    fn a_plain_rule_of_another_role_lifts_the_owner_limit() {
        let rules = [
            PermissionRule::new("All", &[Read, Write]).if_owner(),
            PermissionRule::new("Manager", &[Read, Write]),
        ];
        let rights = RoleRights::of(&roles(&["Manager"]), &rules);
        assert!(rights.owner_only.is_empty());
    }
}
