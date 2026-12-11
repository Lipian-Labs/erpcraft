// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/custom_docperm/custom_docperm.json,
// frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Permission Rule: a tenant's own copy of the permission rules, Frappe's Custom DocPerm.
//!
//! - Every tenant gets the record types' default rules (`erpcraft_meta::default_permissions`)
//!   when it is created, and the tenants that exist get them from the migration
//!   (`20261214100000_roles_and_permissions.sql`), so a tenant changes its own rules and the
//!   decision reads only these. Frappe copies DocPerm into Custom DocPerm the first time a site
//!   changes a DocType's rules (`setup_custom_perms`); seeding at once gives the same result
//!   with one source to read.
//! - `role` links to the role, so renaming a role keeps its rules. `record_type` names the record
//!   type the rule governs (Frappe's `parent`); there is no table of record types to link to, so
//!   the database checks its shape only.
//! - One check field per `erpcraft_meta::PermissionType`, named as Frappe names them, with
//!   Custom DocPerm's defaults (read and export on, the rest off), and `if_owner`.
//! - One rule per record type, role and owner flag, and the contradictions Frappe refuses
//!   (cancel without submit, submit, cancel or amend without write) and write without read are
//!   refused by checks in the migration.
//! - Named by the server (Frappe names these by a random hash); the seeding names each rule by
//!   the MD5 of its record type, role and owner flag.
//! - Left out: `permlevel`, and the rights ERPCraft does not have (`select`, `print`, `email`,
//!   `share`, `import`, `mask`).

use erpcraft_meta::PermissionType::{self, Create, Delete, Export, Read, Report, Write};
use erpcraft_meta::{Field, FieldKind, NamingRule, PermissionRule, RecordType};

use crate::permissions::SYSTEM_MANAGER_ROLE;

/// Longest record type name (`erpcraft_meta::MAX_IDENTIFIER_LENGTH`), the length of the fields
/// that hold one.
pub(crate) const RECORD_TYPE_NAME_LENGTH: u16 = 63;

/// The Permission Rule record type.
pub fn permission_rule() -> RecordType {
    let record_type = Field::new(
        "record_type",
        "Record Type",
        FieldKind::Data { max_length: RECORD_TYPE_NAME_LENGTH },
    );
    let permissions = PermissionType::ALL.into_iter().map(permission_field).collect();
    RecordType::standalone("permission_rule", "Permission Rule", NamingRule::Custom)
        .section(
            None,
            vec![
                Field::link("role", "Role", "role").required().in_list_view(),
                record_type.required().in_list_view(),
                Field::check("if_owner", "If Owner", false),
            ],
        )
        .section(Some("Permissions"), permissions)
        .permission(PermissionRule::new(
            SYSTEM_MANAGER_ROLE,
            &[Read, Write, Create, Delete, Report, Export],
        ))
}

/// The check field of one permission type, defaulting as Custom DocPerm's does.
fn permission_field(kind: PermissionType) -> Field {
    let default = matches!(kind, Read | Export);
    Field::check(kind.as_str(), label(kind), default)
}

fn label(kind: PermissionType) -> &'static str {
    match kind {
        PermissionType::Read => "Read",
        PermissionType::Write => "Write",
        PermissionType::Create => "Create",
        PermissionType::Delete => "Delete",
        PermissionType::Submit => "Submit",
        PermissionType::Cancel => "Cancel",
        PermissionType::Amend => "Amend",
        PermissionType::Report => "Report",
        PermissionType::Export => "Export",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_type_names_fit_the_field() {
        assert_eq!(usize::from(RECORD_TYPE_NAME_LENGTH), erpcraft_meta::MAX_IDENTIFIER_LENGTH);
    }

    #[test]
    fn has_one_check_field_per_permission_type_named_as_the_type() {
        let record_type = permission_rule();
        for kind in PermissionType::ALL {
            let field = record_type.field(kind.as_str()).unwrap();
            assert!(matches!(field.kind, FieldKind::Check { .. }), "{}", kind.as_str());
        }
    }
}
