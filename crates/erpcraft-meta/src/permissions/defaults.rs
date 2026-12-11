// SPDX-License-Identifier: AGPL-3.0-only
//! The default permission rules of a schema, as the platform seeds them for every tenant.
//!
//! Frappe keeps a record type's rules in its definition (DocPerm) and copies them into Custom
//! DocPerm once a site changes them (`setup_custom_perms` in `permissions.py`). ERPCraft seeds
//! every tenant's stored rules from these defaults at once, so the stored rules are the only
//! ones the decision reads, and a tenant changes its own copy.

use std::collections::BTreeSet;

use crate::permissions::rule::DefaultPermission;
use crate::schema::Schema;

/// Every record type's default rules, in schema order and then the order each record type lists
/// them. A record type without rules gives none: no rule, no access.
pub fn default_permissions(schema: &Schema) -> Vec<DefaultPermission> {
    schema
        .record_types()
        .iter()
        .flat_map(|record_type| {
            record_type.permissions.iter().map(|rule| DefaultPermission {
                record_type: record_type.name.clone(),
                rule: rule.clone(),
            })
        })
        .collect()
}

/// Every role a default rule names, sorted: each tenant needs these roles before the rules can
/// point at them (Frappe makes the roles a DocType names when it installs it,
/// `make_module_and_roles`).
pub fn default_roles(schema: &Schema) -> Vec<String> {
    let roles: BTreeSet<&str> = schema
        .record_types()
        .iter()
        .flat_map(|record_type| record_type.permissions.iter().map(|rule| rule.role.as_str()))
        .collect();
    roles.into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Field, NamingRule, RecordType};
    use crate::permissions::kind::PermissionType::{Read, Write};
    use crate::permissions::rule::PermissionRule;

    fn record_type(name: &str, rules: Vec<PermissionRule>) -> RecordType {
        let mut record_type = RecordType::standalone(name, "Thing", NamingRule::Custom)
            .section(None, vec![Field::data("title", "Title")]);
        for rule in rules {
            record_type = record_type.permission(rule);
        }
        record_type
    }

    #[test]
    fn lists_every_rule_with_its_record_type_and_skips_types_without_rules() {
        let schema = Schema::new(vec![
            record_type("alpha", vec![PermissionRule::new("Manager", &[Read, Write])]),
            record_type("beta", vec![]),
            record_type("gamma", vec![PermissionRule::new("All", &[Read])]),
        ])
        .unwrap();
        let defaults = default_permissions(&schema);
        let pairs: Vec<(&str, &str)> = defaults
            .iter()
            .map(|default| (default.record_type.as_str(), default.rule.role.as_str()))
            .collect();
        assert_eq!(pairs, [("alpha", "Manager"), ("gamma", "All")]);
        assert_eq!(default_roles(&schema), ["All", "Manager"]);
    }
}
