// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py,
// frappe/core/doctype/user_permission/user_permission.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`UserPermission`]: one restriction of a user to one record, and the allowed records it gives
//! for a record type (a port of `get_allowed_docs_for_doctype` and
//! `filter_allowed_docs_for_doctype`).

/// Where a user permission applies (Frappe's `apply_to_all_doctypes` and `applicable_for`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applicability {
    /// Wherever the restricted record type appears: itself, and every link to it.
    AllRecordTypes,
    /// Only on this record type: its own records, or its links to the restricted type.
    Only(String),
}

/// The user may see the record `for_value` of record type `allow`; once a user has any for a
/// record type, the records of that type they may see are exactly those allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPermission {
    /// The record type restricted.
    pub allow: String,
    /// The id of the record allowed.
    pub for_value: i64,
    /// Where the restriction applies.
    pub applicable: Applicability,
}

impl UserPermission {
    /// `true` if the restriction applies on record type `record_type`.
    fn applies_on(&self, record_type: &str) -> bool {
        match &self.applicable {
            Applicability::AllRecordTypes => true,
            Applicability::Only(only) => only == record_type,
        }
    }
}

/// The ids of record type `allow` that `permissions` allow on record type `on`, sorted and
/// without repeats. Empty means the user is not restricted there (Frappe's
/// `get_allowed_docs_for_doctype`: "if allowed_docs is empty … no applicable permission").
pub(crate) fn allowed_ids(permissions: &[UserPermission], allow: &str, on: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = permissions
        .iter()
        .filter(|permission| permission.allow == allow && permission.applies_on(on))
        .map(|permission| permission.for_value)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permission(allow: &str, for_value: i64, applicable: Applicability) -> UserPermission {
        UserPermission { allow: allow.to_owned(), for_value, applicable }
    }

    #[test]
    fn a_restriction_for_all_record_types_applies_everywhere() {
        let permissions = [permission("company", 7, Applicability::AllRecordTypes)];
        assert_eq!(allowed_ids(&permissions, "company", "company"), [7]);
        assert_eq!(allowed_ids(&permissions, "company", "sales_invoice"), [7]);
        assert!(allowed_ids(&permissions, "currency", "company").is_empty());
    }

    #[test]
    fn a_restriction_for_one_record_type_applies_only_there() {
        let only = Applicability::Only("sales_invoice".to_owned());
        let permissions = [permission("company", 7, only), permission("company", 3, only_all())];
        assert_eq!(allowed_ids(&permissions, "company", "sales_invoice"), [3, 7]);
        assert_eq!(allowed_ids(&permissions, "company", "journal_entry"), [3]);
    }

    fn only_all() -> Applicability {
        Applicability::AllRecordTypes
    }
}
