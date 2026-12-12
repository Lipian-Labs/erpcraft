// SPDX-License-Identifier: AGPL-3.0-only
//! Create, read, replace, update, delete and list for any record type of a checked
//! `erpcraft_meta::Schema`, over Postgres, built from the definitions alone (#13): the library
//! the HTTP server calls for every record route.
//!
//! - **On the caller's transaction.** Every method takes the caller's connection and opens no
//!   transaction, so the write, its audit row and the server's idempotency row commit together.
//! - **Guarded.** Every operation asks `erpcraft_permissions` before data is reached (`authorize`
//!   for one record, `list_filter` for a list), and every query names the tenant.
//! - **Names at the edge, ids inside.** A name in a key is turned into the id once; a link in a
//!   body carries the target's name and is stored as its id, and goes out as the name again. A
//!   link naming no record and one the caller's user permissions refuse are refused alike, as
//!   [`RecordError::Invalid`] naming the field, so neither tells whether the record exists.
//! - **Checked before the database.** Unknown, read-only and mistyped fields, required fields,
//!   select options and data lengths are refused with [`RecordError::Invalid`] naming each field;
//!   the database's own refusals are mapped too (a unique key to [`RecordError::Conflict`]).
//! - **Audited.** Every create, change and delete writes its `erpcraft_audit` row on the same
//!   connection.
//! - **Safe SQL.** Identifiers come only from the checked schema (`erpcraft_meta::SqlIdent`);
//!   every value is a bound parameter.
//!
//! Some platform record types are written by their own crates and refuse the generic writes
//! ([`RecordError::NotAllowedHere`]); the crate's README lists them.

mod body;
mod cursor;
mod defaults;
mod error;
mod ops;
mod policy;
mod records;
mod scope;
mod shape;
mod sql;
mod store;

pub use erpcraft_api::Record;
pub use error::RecordError;
pub use records::Records;
pub use scope::{Key, Page, PageRequest, Scope, Stored};
