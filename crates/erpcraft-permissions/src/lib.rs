// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's permission checks over Postgres (#61): a library the API server (#65) calls on
//! every request; it has no routes.
//!
//! - [`authorize`]: may this user do this to this record (by id or by name), to a record being
//!   created, or to the record type? It loads the user's roles and user permissions, the
//!   tenant's rules for the record type and the record's link values, and asks
//!   `erpcraft_core::permissions` (a port of Frappe's `has_permission`, pure).
//! - [`list_filter`]: the rows of a record type the user may read, as a parameterized `WHERE`
//!   condition and its bind values ([`ListFilter`]), so lists are filtered in SQL and never after
//!   fetching. A list never holds a row [`authorize`] would refuse to read.
//! - [`load_policy`]: what [`authorize`] loads for one record type, once, as a [`Policy`] whose
//!   [`Policy::decide`] answers for any record's facts in memory, for a caller that asks several
//!   times and must make the same queries however many. [`Policy::allows_row_link`] answers the
//!   same way for a link in a child row, which the decision does not read. [`load_stored_facts`]
//!   loads the facts of many stored records of one type in one query, for the same decision.
//! - [`link_restrictions`]: the link fields of a record type the user's user permissions
//!   restrict, with the ids each may hold, for a reader that shows link values a record held
//!   once (its history hides the ones outside them), by the rule [`authorize`] applies.
//! - [`record_type_rights`] and [`Policy::rights`]: what a user's roles grant on record types as
//!   a whole, for the server's descriptions of record types to the UI; they decide nothing.
//!
//! The decision lives in `erpcraft-core`, which has no database code and runs anywhere; this
//! crate holds the queries, as `erpcraft-auth` holds sign-in's. Identifiers in the SQL come only
//! from the checked schema (`erpcraft_meta::SqlIdent`); every value is a bind. The tables, the
//! seeding of the standard roles and rules, and the grants are in `erpcraft-db`'s
//! `migrations/20261214100000_roles_and_permissions.sql`, and the Postgres tests in `erpcraft-db`'s
//! `tests/roles_permissions.rs`.

mod error;
mod filter;
mod guard;
mod load;

pub use error::PermissionError;
pub use filter::ListFilter;
pub use guard::{
    Policy, Request, Subject, authorize, link_restrictions, list_filter, load_policy,
    load_stored_facts, record_type_rights,
};
pub use load::RecordKey;
