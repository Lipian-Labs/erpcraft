// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/role/role.json,
// frappe/core/doctype/role/role.py, frappe/core/doctype/has_role/has_role.json),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Role, and Has Role: the roles of a tenant and the rows that give them to a user.
//!
//! - A role is named by `role_name`, required and unique per tenant, as Frappe names a role by
//!   its title (`autoname: field:role_name`). The database also keeps `name` equal to it, and
//!   refuses an empty or untrimmed one (`20261214100000_roles_and_permissions.sql`).
//! - `disabled` defaults to false. Frappe removes a disabled role from every user
//!   (`remove_roles`); ERPCraft keeps the rows and the decision ignores the role while it is
//!   disabled, so enabling it again gives it back. The standard roles cannot be disabled,
//!   renamed or deleted (`role.py`, `STANDARD_ROLES`; enforced by the migration).
//! - Left out: `desk_access`, `two_factor_auth`, `home_page`, `restrict_to_domain` and
//!   `is_custom`, until what they govern exists.
//! - Has Role is a child record type whose rows sit in the User's `roles` table field
//!   (`user__roles`), as Frappe's Has Role rows sit in the User's `roles` table. ERPCraft's child
//!   tables fit it: one link per row, deleted with the user. The automatic role `All` is never
//!   stored there: every enabled user has it (`erpcraft_core::permissions::UserRoles`).
//! - Rules: the System Manager manages roles, as `role.json` gives it.

use erpcraft_meta::PermissionType::{Create, Delete, Read, Report, Write};
use erpcraft_meta::{Field, NamingRule, PermissionRule, RecordType};

use crate::permissions::SYSTEM_MANAGER_ROLE;

/// The Role record type, named by its role name.
pub fn role() -> RecordType {
    let naming = NamingRule::Field { field: "role_name".to_owned() };
    RecordType::standalone("role", "Role", naming)
        .section(
            None,
            vec![
                Field::data("role_name", "Role Name").required().unique().in_list_view(),
                Field::check("disabled", "Disabled", false).in_list_view(),
            ],
        )
        .permission(PermissionRule::new(
            SYSTEM_MANAGER_ROLE,
            &[Read, Write, Create, Delete, Report],
        ))
}

/// Has Role: one role given to a user, a row of the User's `roles` table field.
pub fn has_role() -> RecordType {
    RecordType::child("has_role", "Has Role")
        .section(None, vec![Field::link("role", "Role", "role").required().in_list_view()])
}
