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
//!   body carries the target's name and is stored as its id, and goes out as the name again,
//!   with the id next to it in `_links` (`erpcraft_api::LINKS_KEY`, #77). A write that sends
//!   `_links` back links by the ids the stored record holds, so a body saved before a rename
//!   still names the records it was read with; an id the record does not hold is used only if
//!   its record is called what the field says, so ids cannot be tried to learn names. A link
//!   naming no record (by name or by id) and a link the caller's user permissions refuse, in
//!   the record or in one of its child rows, are refused alike, as [`RecordError::Invalid`]
//!   naming the field (`lines[1].company` in a row), so neither tells whether the record exists.
//! - **Checked before the database.** Unknown, read-only and mistyped fields, required fields,
//!   select options and data lengths are refused with [`RecordError::Invalid`] naming each field;
//!   the database's own refusals are mapped too (a unique key to [`RecordError::Conflict`]).
//! - **Audited.** Every create, change and delete writes its `erpcraft_audit` row on the same
//!   connection.
//! - **Versioned.** Every record read or written comes with its version ([`Stored::version`]),
//!   which changes on every stored change of it and never repeats; a replace, update or delete
//!   may state the version it expects ([`WriteTarget`]) and is refused with
//!   [`RecordError::PreconditionFailed`] when the record has another. The version is the
//!   record's own stored state: renaming a linked record does not move it.
//! - **Filtered lists.** A list takes field filters (`erpcraft_api::FieldFilter`, #131),
//!   checked by the same rules as the change feed's list subscriptions ([`Filterable`]) before
//!   anything is read, refused as [`RecordError::BadFilter`], and added to the permission's
//!   condition, so a filtered list never shows a row the unfiltered one would not.
//! - **Safe SQL.** Identifiers come only from the checked schema (`erpcraft_meta::SqlIdent`);
//!   every value is a bound parameter.
//!
//! Some platform record types are written by their own crates and refuse the generic writes
//! ([`RecordError::NotAllowedHere`]); the crate's README lists them.

mod body;
mod cursor;
mod defaults;
mod error;
mod filter;
mod ops;
mod policy;
mod records;
mod scope;
mod shape;
mod sql;
mod store;
mod version;

pub use erpcraft_api::{Record, RecordVersion};
pub use error::RecordError;
pub use filter::{BadFilter, Filter, Filterable};
pub use records::Records;
pub use scope::{Key, Page, PageRequest, Scope, Stored, WriteTarget};
