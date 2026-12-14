// SPDX-License-Identifier: AGPL-3.0-only
//! The permission decision (#61): may this user do this to this record. Pure, with no I/O, so it
//! runs the same on the server and in tests; `erpcraft-permissions` loads its inputs from
//! Postgres and writes the list filter as SQL.
//!
//! - [`Access::decide`] answers for one record or for the record type, with a [`Refusal`] saying
//!   why not. It ports Frappe's `has_permission` (see the `decide` module for the order and what
//!   is left out).
//! - [`Access::type_rights`] says what the roles grant on the record type as a whole
//!   ([`TypeRights`]), for a UI deciding which screens and buttons to show; it decides nothing.
//! - [`Access::list_filter`] gives the rows of a record type the user may read, as conditions
//!   for SQL ([`RowFilter`]); a list never holds a row [`Access::decide`] would refuse.
//! - [`row_link_allowed`] says whether the user permissions let a child row link to a record:
//!   the decision reads the record's own links only, so a write asks this for each row's link.
//! - [`UserRoles`] builds the roles a user acts with: none if the user is disabled, never a
//!   disabled role, and `All` for every enabled user.
//!
//! Deny by default: a user is allowed only what some rule of one of their roles grants, and
//! nobody stands above the rules.

mod decide;
mod list;
mod record;
mod refusal;
mod restrict;
mod role_rights;
mod roles;
mod user_permission;

#[cfg(test)]
mod tests;

pub use decide::{Access, Actor, Target, TypeRights};
pub use list::{RowCondition, RowFilter};
pub use record::RecordFacts;
pub use refusal::Refusal;
pub use restrict::{LinkRestriction, link_restrictions, row_link_allowed};
pub use roles::{ALL_ROLE, AssignedRole, STANDARD_ROLES, SYSTEM_MANAGER_ROLE, UserRoles};
pub use user_permission::{Applicability, UserPermission};
