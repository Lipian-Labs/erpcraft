// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed (#14): a WebSocket at `erpcraft_api::CHANGES_PATH` that tells signed-in
//! users which records they may read have changed, speaking `erpcraft_api`'s `ClientMessage`
//! and `ServerMessage` as JSON text frames. Its source is the audit log, read in commit-safe
//! order by one reader per process; see the crate's README, "Change feed".

mod access;
mod cursor;
mod deleted;
mod deliver;
mod error;
mod filter;
mod hub;
mod protocol;
mod reader;
mod row;
mod session;
mod socket;
mod source;
mod subscribe;
mod targets;

pub(crate) use hub::ChangeFeed;
pub(crate) use row::api_operation;
pub(crate) use socket::change_routes;
