// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Loading a tenant's rules for one record type (Frappe's `get_valid_perms`, which reads Custom
//! DocPerm; every ERPCraft tenant has its own copy, so there is nothing else to read).
//!
//! Rules are read for every role, not only the user's: the decision picks the ones that apply,
//! and one query serves every user of the tenant.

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

/// A stored rule: role, owner flag, then one flag per permission type in [`COLUMN_ORDER`].
type RuleRow = (String, bool, bool, bool, bool, bool, bool, bool, bool, bool, bool);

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

fn rule_from_row(row: RuleRow) -> PermissionRule {
    let (role, if_owner, read, write, create, delete, submit, cancel, amend, report, export) = row;
    let flags = [read, write, create, delete, submit, cancel, amend, report, export];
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
        let positions: Vec<usize> = COLUMN_ORDER
            .iter()
            .map(|kind| RULES.find(&format!("p.\"{}\"", kind.as_str())).unwrap())
            .collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{positions:?}");
    }
}
