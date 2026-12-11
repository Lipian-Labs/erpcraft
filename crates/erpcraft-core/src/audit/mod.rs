// SPDX-License-Identifier: AGPL-3.0-only
//! The audit log's pure half (#62): what changed in a record, ready to be written as one row.
//! `erpcraft-audit` writes the row in the caller's transaction and reads a record's history back;
//! the table is `erpcraft-db`'s `migrations/20261215090000_audit_log.sql`.
//!
//! - An [`Event`] is one operation on one record (create, change, delete, submit, cancel) with
//!   the record as it was and as it is ([`Record`]: its name and its field values as JSON).
//! - [`Diff::changes`] turns it into [`Changes`]: the fields that differ with their old and new
//!   values, and the child-table rows added, removed and changed (a port of Frappe's `get_diff`).
//!   A change that changes nothing gives no row; every other operation gives one, because the
//!   operation itself is the event.
//! - A field marked `sensitive` never appears, neither its name nor its value. A field marked
//!   `personal` appears only as "changed" ([`FieldChange::Personal`]), never with a value, so
//!   erasing a person's record leaves the history true but holding none of their data. The
//!   record's name is kept only when its naming field is neither ([`Diff::record_name`]).
//! - Only the fields of the record type's definition are read; any other key in the values is
//!   ignored, so nothing reaches the log that the definition does not name.

mod changes;
mod diff;
mod error;
mod event;

#[cfg(test)]
mod tests;

pub use changes::{Changes, FieldChange, RowChange, RowKind};
pub use diff::Diff;
pub use error::AuditError;
pub use event::{Event, Operation, Record, Values};
