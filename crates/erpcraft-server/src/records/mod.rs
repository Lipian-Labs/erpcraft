// SPDX-License-Identifier: AGPL-3.0-only
//! The record routes of every record type, from data: the route table built once from
//! `erpcraft_meta::routes`, one generic handler per operation, reads in a read-only snapshot
//! and writes in an idempotent, retried `SERIALIZABLE` transaction, a record's version in
//! `ETag` and a write's expected version in `If-Match`; and each record's history from the
//! audit log.

mod context;
mod history;
mod location;
mod mount;
mod precondition;
mod read;
mod refusal;
mod table;
mod write;

pub(crate) use history::{BAD_CURSOR, BAD_QUERY, before_of, history_limit, wire_entry};
pub(crate) use location::location;
pub(crate) use mount::record_routes;
pub(crate) use table::{RouteTable, RouteTarget};
