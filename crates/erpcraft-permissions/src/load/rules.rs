// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Loading a tenant's rules for one record type (Frappe's `get_valid_perms`, which reads Custom
//! DocPerm; every ERPCraft tenant has its own copy, so there is nothing else to read).
//!
//! Rules are read for every role, not only the user's: the decision picks the ones that apply,
//! and one query serves every user of the tenant. [`load_all_rules`] reads the tenant's rules
//! for every record type at once, for the list of record types a user has rights on.

use std::collections::HashMap;

use erpcraft_auth::TenantId;
use erpcraft_meta::PermissionType::{
    Amend, Cancel, Create, Delete, Export, Read, Report, Submit, Write,
};
use erpcraft_meta::{PermissionRule, PermissionSet, PermissionType};
use sqlx::PgConnection;

use crate::error::PermissionError;

/// Every rule of tenant `$1` for record type `$2`, with its role's name.
const RULES: &str = "SELECT r.name, p.if_owner, \
            p.\"read\", p.\"write\", p.\"create\", p.\"delete\", p.\"submit\", p.\"cancel\", \
            p.\"amend\", p.\"report\", p.\"export\" \
       FROM permission_rule AS p \
       JOIN \"role\" AS r ON r.tenant_id = p.tenant_id AND r.id = p.\"role\" \
      WHERE p.tenant_id = $1 AND p.record_type = $2";

/// Every rule of tenant `$1`, with its record type and its role's name; the columns after the
/// record type are [`RULES`]'.
const ALL_RULES: &str = "SELECT p.record_type, r.name, p.if_owner, \
            p.\"read\", p.\"write\", p.\"create\", p.\"delete\", p.\"submit\", p.\"cancel\", \
            p.\"amend\", p.\"report\", p.\"export\" \
       FROM permission_rule AS p \
       JOIN \"role\" AS r ON r.tenant_id = p.tenant_id AND r.id = p.\"role\" \
      WHERE p.tenant_id = $1";

/// A stored rule: role, owner flag, then one flag per permission type in [`COLUMN_ORDER`].
type RuleRow = (String, bool, bool, bool, bool, bool, bool, bool, bool, bool, bool);

/// A stored rule with its record type first, then the columns of a [`RuleRow`].
type TypedRuleRow = (String, String, bool, bool, bool, bool, bool, bool, bool, bool, bool, bool);

/// The permission types in the order [`RULES`] selects their columns.
const COLUMN_ORDER: [PermissionType; 9] =
    [Read, Write, Create, Delete, Submit, Cancel, Amend, Report, Export];

/// The rules of `tenant` for record type `record_type`.
///
/// # Errors
/// [`PermissionError::Database`].
pub(crate) async fn load_rules(
    conn: &mut PgConnection,
    tenant: TenantId,
    record_type: &str,
) -> Result<Vec<PermissionRule>, PermissionError> {
    let rows: Vec<RuleRow> =
        sqlx::query_as(RULES).bind(tenant.0).bind(record_type).fetch_all(conn).await?;
    Ok(rows.into_iter().map(rule_from_row).collect())
}

/// The rules of `tenant` for every record type, by record type; a record type with no rule has
/// no entry.
///
/// # Errors
/// [`PermissionError::Database`].
pub(crate) async fn load_all_rules(
    conn: &mut PgConnection,
    tenant: TenantId,
) -> Result<HashMap<String, Vec<PermissionRule>>, PermissionError> {
    let rows: Vec<TypedRuleRow> = sqlx::query_as(ALL_RULES).bind(tenant.0).fetch_all(conn).await?;
    let mut rules: HashMap<String, Vec<PermissionRule>> = HashMap::new();
    for row in rows {
        let (record_type, role, if_owner, read, write, create, delete, submit, cancel, amend) =
            (row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8, row.9);
        let flags = [read, write, create, delete, submit, cancel, amend, row.10, row.11];
        rules.entry(record_type).or_default().push(rule_of(role, if_owner, flags));
    }
    Ok(rules)
}

fn rule_from_row(row: RuleRow) -> PermissionRule {
    let (role, if_owner, read, write, create, delete, submit, cancel, amend, report, export) = row;
    rule_of(role, if_owner, [read, write, create, delete, submit, cancel, amend, report, export])
}

/// The rule of `role` granting the permission types whose flag in `flags` (in [`COLUMN_ORDER`])
/// is set.
fn rule_of(role: String, if_owner: bool, flags: [bool; 9]) -> PermissionRule {
    let permissions = COLUMN_ORDER
        .into_iter()
        .zip(flags)
        .filter(|(_, granted)| *granted)
        .fold(PermissionSet::empty(), |set, (kind, _)| set.with(kind));
    PermissionRule { role, permissions, if_owner }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_order_is_every_permission_type_once() {
        let mut sorted = COLUMN_ORDER;
        sorted.sort();
        let mut all = PermissionType::ALL;
        all.sort();
        assert_eq!(sorted, all);
    }

    #[test]
    fn a_row_becomes_the_rule_it_stores() {
        let row =
            ("Clerk".to_owned(), true, true, true, false, false, false, false, false, true, false);
        let rule = rule_from_row(row);
        assert_eq!(rule, PermissionRule::new("Clerk", &[Read, Write, Report]).if_owner());
    }

    #[test]
    fn the_query_selects_the_columns_in_column_order() {
        for query in [RULES, ALL_RULES] {
            let positions: Vec<usize> = COLUMN_ORDER
                .iter()
                .map(|kind| query.find(&format!("p.\"{}\"", kind.as_str())).unwrap())
                .collect();
            assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{positions:?}");
        }
        // The tenant-wide query is the per-type one with the record type in front.
        let after_record_type = ALL_RULES.strip_prefix("SELECT p.record_type, ").unwrap();
        let common = RULES.strip_prefix("SELECT ").unwrap();
        let common = common.split(" WHERE").next().unwrap();
        assert!(after_record_type.starts_with(common), "{ALL_RULES}");
    }
}
