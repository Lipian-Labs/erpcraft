// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/doctype/doctype.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! The checks on a record type's permission rules, run by [`crate::Schema::new`]: a port of
//! `validate_permissions` in Frappe's `doctype.py`.
//!
//! Ported, in Frappe's order: `check_atleast_one_set` (a rule grants read, write, create,
//! submit or cancel; Frappe also counts `select`, which ERPCraft leaves out), `check_double` (one
//! rule per role and owner flag), `check_permission_dependency` (cancel needs submit; submit,
//! cancel and amend need write; Frappe's "amend without cancel" message checks write, and four
//! ERPNext rules grant amend without cancel, so write is what is checked here) and
//! `check_if_submittable` (submit and amend only on a submittable record type).
//!
//! ERPCraft's own, not Frappe's: a role name is a valid record name (non-empty, trimmed, at most
//! 140 characters, no control characters); write needs read (no ERPNext rule grants write
//! without read, and a record cannot be changed by someone who cannot load it); and a child
//! record type has no rules, because its rows are read and changed through their parent (as
//! Frappe's `has_child_permission` checks the parent).
//!
//! Not ported, because what they guard is left out: `check_level_zero_is_set` (permission
//! levels), `check_if_importable` (import), `remove_rights_for_single` (single record types) and
//! `validate_permission_for_all_role` (custom record types made in the UI).

use std::collections::HashSet;

use crate::definition::{DEFAULT_DATA_LENGTH, RecordType};
use crate::error::MetaError;
use crate::permissions::kind::PermissionType::{self, Amend, Cancel, Create, Read, Submit, Write};
use crate::permissions::rule::PermissionRule;
use crate::permissions::set::PermissionSet;

/// Checks every permission rule of `record_type`.
///
/// # Errors
/// The first refused rule, as a [`MetaError`] naming the record type and role.
pub(crate) fn check_rules(record_type: &RecordType) -> Result<(), MetaError> {
    if record_type.permissions.is_empty() {
        return Ok(());
    }
    if record_type.is_child() {
        return Err(MetaError::PermissionsOnChild(record_type.name.clone()));
    }
    let mut seen = HashSet::new();
    for rule in &record_type.permissions {
        check_role_name(record_type, &rule.role)?;
        if !seen.insert((rule.role.as_str(), rule.if_owner)) {
            return Err(MetaError::DuplicatePermissionRule {
                record_type: record_type.name.clone(),
                role: rule.role.clone(),
                if_owner: rule.if_owner,
            });
        }
        let problem = permission_rule_problem(rule.permissions, record_type.submittable);
        if let Some(problem) = problem {
            return Err(invalid(record_type, rule, problem));
        }
    }
    Ok(())
}

/// What is wrong with a rule granting `permissions` on a record type that is `submittable` or
/// not, if anything: the same checks [`crate::Schema::new`] runs, for rules stored elsewhere.
pub fn permission_rule_problem(
    permissions: PermissionSet,
    submittable: bool,
) -> Option<&'static str> {
    let has = |kind: PermissionType| permissions.contains(kind);
    if ![Read, Write, Create, Submit, Cancel].into_iter().any(has) {
        return Some("grants none of read, write, create, submit or cancel");
    }
    if has(Cancel) && !has(Submit) {
        return Some("grants cancel without submit");
    }
    if (has(Submit) || has(Cancel) || has(Amend)) && !has(Write) {
        return Some("grants submit, cancel or amend without write");
    }
    if has(Write) && !has(Read) {
        return Some("grants write without read");
    }
    if (has(Submit) || has(Amend)) && !submittable {
        return Some("grants submit or amend on a record type that is not submittable");
    }
    None
}

fn check_role_name(record_type: &RecordType, role: &str) -> Result<(), MetaError> {
    let too_long = role.chars().count() > usize::from(DEFAULT_DATA_LENGTH);
    let untrimmed = role.trim() != role;
    if role.is_empty() || untrimmed || too_long || role.chars().any(char::is_control) {
        return Err(MetaError::InvalidPermissionRole {
            record_type: record_type.name.clone(),
            role: role.to_owned(),
        });
    }
    Ok(())
}

fn invalid(record_type: &RecordType, rule: &PermissionRule, problem: &'static str) -> MetaError {
    MetaError::InvalidPermissionRule {
        record_type: record_type.name.clone(),
        role: rule.role.clone(),
        problem,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Field, NamingRule};
    use crate::permissions::kind::PermissionType::{Delete, Export, Report};
    use crate::schema::Schema;

    fn thing(rules: Vec<PermissionRule>) -> RecordType {
        let mut record_type = RecordType::standalone("thing", "Thing", NamingRule::Custom)
            .section(None, vec![Field::data("title", "Title")]);
        for rule in rules {
            record_type = record_type.permission(rule);
        }
        record_type
    }

    fn refusal(record_type: RecordType) -> MetaError {
        Schema::new(vec![record_type]).unwrap_err()
    }

    #[test]
    fn accepts_frappe_shaped_rules() {
        let rules = vec![
            PermissionRule::new("System Manager", &[Read, Write, Create, Delete, Report, Export]),
            PermissionRule::new("All", &[Read]),
            PermissionRule::new("All", &[Read, Write, Delete]).if_owner(),
        ];
        assert!(Schema::new(vec![thing(rules)]).is_ok());
    }

    #[test]
    fn accepts_submit_cancel_and_amend_on_a_submittable_record_type() {
        let rule = PermissionRule::new("Accounts User", &[Read, Write, Submit, Cancel, Amend]);
        assert!(Schema::new(vec![thing(vec![rule]).submittable()]).is_ok());
    }

    #[test]
    fn refuses_bad_role_names() {
        let long = "r".repeat(usize::from(DEFAULT_DATA_LENGTH) + 1);
        for role in ["", " Padded", "Two\nLines", long.as_str()] {
            let error = refusal(thing(vec![PermissionRule::new(role, &[Read])]));
            assert!(matches!(error, MetaError::InvalidPermissionRole { .. }), "{role:?}");
        }
    }

    #[test]
    fn refuses_a_second_rule_for_the_same_role_and_owner_flag() {
        let rules = vec![PermissionRule::new("All", &[Read]), PermissionRule::new("All", &[Read])];
        assert_eq!(
            refusal(thing(rules)),
            MetaError::DuplicatePermissionRule {
                record_type: "thing".into(),
                role: "All".into(),
                if_owner: false,
            }
        );
    }

    #[test]
    fn refuses_contradictory_rules() {
        let submittable = |kinds: &[_]| thing(vec![PermissionRule::new("R", kinds)]).submittable();
        for (record_type, problem) in [
            (thing(vec![PermissionRule::new("R", &[Report, Export])]), "grants none of"),
            (submittable(&[Read, Write, Cancel]), "cancel without submit"),
            (submittable(&[Read, Submit]), "without write"),
            (submittable(&[Read, Amend]), "without write"),
            (thing(vec![PermissionRule::new("R", &[Write])]), "write without read"),
            (thing(vec![PermissionRule::new("R", &[Read, Write, Submit])]), "not submittable"),
        ] {
            let error = refusal(record_type);
            assert!(
                matches!(&error, MetaError::InvalidPermissionRule { problem: found, .. }
                    if found.contains(problem)),
                "{problem}: {error:?}"
            );
        }
    }

    #[test]
    fn refuses_rules_on_a_child_record_type() {
        let row = RecordType::child("row", "Row")
            .section(None, vec![Field::int("n", "N")])
            .permission(PermissionRule::new("All", &[Read]));
        assert_eq!(refusal(row), MetaError::PermissionsOnChild("row".into()));
    }
}
