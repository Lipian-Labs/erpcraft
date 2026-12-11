// SPDX-License-Identifier: AGPL-3.0-only
//! Permission rules as data on the record type (#61): for a role, what it may do to the record
//! type's records, as Frappe's DocPerm rows say.
//!
//! - [`PermissionType`] and [`PermissionSet`]: the operations a rule allows.
//! - [`PermissionRule`]: one rule; a record type lists its defaults
//!   ([`crate::RecordType::permission`]), checked by [`crate::Schema::new`] (`check`).
//! - [`default_permissions`] and [`default_roles`]: what the platform seeds for every tenant.
//! - [`LinkColumn`] and [`crate::Schema::table_ident`]: the checked identifiers that permission
//!   SQL is built from.
//!
//! The decision itself is `erpcraft-core`'s `permissions` module; the stored rules per tenant
//! and the SQL filter for lists are `erpcraft-permissions`.

mod check;
mod columns;
mod defaults;
mod kind;
mod rule;
mod set;

pub(crate) use check::check_rules;
pub use check::permission_rule_problem;
pub use columns::LinkColumn;
pub use defaults::{default_permissions, default_roles};
pub use kind::PermissionType;
pub use rule::{DefaultPermission, PermissionRule};
pub use set::PermissionSet;
