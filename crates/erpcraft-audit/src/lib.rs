// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's audit log over Postgres (#62): a library the API server (#65) calls on every
//! create, change, delete, submit and cancel; it has no routes.
//!
//! - [`record`] writes one row for an operation on a record, on the caller's connection: called
//!   inside the transaction that makes the change, the row commits or rolls back with it. What
//!   changed comes from `erpcraft_core::audit::Diff`, which leaves sensitive fields out and keeps
//!   personal fields only as "changed"; a change that changes nothing writes no row.
//! - [`history`] reads a record's rows, newest first and a page at a time, only when
//!   `erpcraft_permissions::authorize` lets the principal read that record.
//! - [`single_history`] does the same for a single record type's one record, keyed by its
//!   tenant, deciding read on the record's link values as `erpcraft-records` does.
//! - [`user_activity`] reads what one user did, their rows across records, newest first, for that
//!   user or a reader who may read their User record, showing only the rows of records the reader
//!   may read now and paging so that what was left out never shows in a page's length.
//! - All three decide read on the record as it is now, then hide in each row the old and new link
//!   values the principal's user permissions refuse today (`null`, the field named in
//!   [`HistoryEntry::hidden`]), never dropping a row.
//! - [`record_security_event`] writes one row in `security_events` for what changes an
//!   account's security but no field of its record (a password set: the user's own change or
//!   an administrator's reset), on the caller's transaction like [`record`].
//! - [`Entry::agent`] and [`HistoryEntry::agent`] name the agent key a user's change came through,
//!   next to the user, when an AI agent made it at the MCP endpoint.
//! - [`record_by_operator`], [`record_tenant_created`], [`record_password_set_by_operator`] and
//!   [`record_agent_key_by_operator`] write the rows of an [`Operator`]: a person at the machine
//!   running the set-up program, with no ERPCraft user signed in. The row names the program as
//!   its system actor and the operating-system account that ran it.
//! - [`record_sign_in_change_by_operator`] writes the same kind of row for a change to how a
//!   tenant's users sign in: its provider, its password rule, its local administrators, a user's
//!   link.
//! - [`record_series_counter_set_by_operator`] writes the audit row of an operator setting a
//!   numbering series' counter forward: a `change` of the counter's `current`.
//!
//! The table, its insert-only trigger, the grants and the design for lawful erasure are in
//! `erpcraft-db`'s `migrations/20261215090000_audit_log.sql`, and the Postgres tests in
//! `erpcraft-db`'s `tests/audit_log.rs`. Every value is a bind; the SQL is fixed text, or
//! identifiers the checked schema hands out (`single_history`'s read of the record's links, and
//! the look-up of a hidden link's names in its target's table).

mod activity;
mod deleted_links;
mod error;
mod hide;
mod operator;
mod operator_series;
mod operator_sign_in;
mod read;
mod security;
mod sight;
mod single;
mod write;

pub use activity::{
    ActivityEntry, ActivityPage, ActivityRequest, MAX_SCANNED_ROWS, USER_RECORD_TYPE, user_activity,
};
pub use error::AuditLogError;
pub use operator::{
    AgentKeyChange, AgentKeyEvent, MAX_OS_USER_CHARS, Operator, TENANT_RECORD_TYPE,
    UNKNOWN_OS_USER, record_agent_key_by_operator, record_by_operator,
    record_password_set_by_operator, record_tenant_created,
};
pub use operator_series::{
    SERIES_RECORD_TYPE, SeriesCounterSet, record_series_counter_set_by_operator,
};
pub use operator_sign_in::{SignInChange, record_sign_in_change_by_operator};
pub use read::{
    DEFAULT_LIMIT, HistoryEntry, HistoryRequest, MAX_LIMIT, Page, StoredActor, history,
};
pub use security::{SecurityEvent, record_security_event};
pub use single::single_history;
pub use write::{Actor, AuditId, Entry, record};
