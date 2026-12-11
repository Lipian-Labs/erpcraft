// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/user_permission/user_permission.json,
// frappe/core/doctype/user_permission/user_permission.py),
// Copyright (c) 2021, Frappe Technologies and contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! User Permission: limits a user to some records of a record type, and so to the records that
//! link to them (a user given company A sees only company A, and only the invoices of A).
//!
//! - `user` links to the user. `allow` names the record type restricted, and `for_value` holds
//!   the id of the record allowed (Frappe stores the name in a dynamic link; ERPCraft's records
//!   are keyed by id, so a rename changes nothing here). No foreign key can check `for_value`,
//!   because its table depends on `allow`.
//! - `apply_to_all_doctypes` (on by default, as in Frappe) applies the restriction wherever the
//!   record type is linked; off, it applies only to the record type named in `applicable_for`.
//!   The database keeps the two consistent and refuses a second identical restriction
//!   (`validate_user_permission`); see `20261214100000_roles_and_permissions.sql`.
//! - Left out: `is_default` (the value a new record's link starts with: a form concern) and
//!   `hide_descendants` (ERPCraft has no tree record types yet, so no descendants are added).
//! - Rules: the System Manager manages them, as `user_permission.json` gives it.

use erpcraft_meta::PermissionType::{Create, Delete, Export, Read, Report, Write};
use erpcraft_meta::{Field, FieldKind, NamingRule, PermissionRule, RecordType};

use crate::permissions::SYSTEM_MANAGER_ROLE;
use crate::record_types::permission_rule::RECORD_TYPE_NAME_LENGTH;

/// The User Permission record type.
pub fn user_permission() -> RecordType {
    let record_type_field = |name: &str, label: &str| {
        Field::new(name, label, FieldKind::Data { max_length: RECORD_TYPE_NAME_LENGTH })
    };
    RecordType::standalone("user_permission", "User Permission", NamingRule::Custom)
        .section(
            None,
            vec![
                Field::link("user", "User", "user").required().in_list_view(),
                record_type_field("allow", "Allow").required().in_list_view(),
                Field::int("for_value", "For Value").required().in_list_view(),
            ],
        )
        .section(
            Some("Advanced Control"),
            vec![
                Field::check("apply_to_all_doctypes", "Apply To All Record Types", true),
                record_type_field("applicable_for", "Applicable For"),
            ],
        )
        .permission(PermissionRule::new(
            SYSTEM_MANAGER_ROLE,
            &[Read, Write, Create, Delete, Report, Export],
        ))
}
