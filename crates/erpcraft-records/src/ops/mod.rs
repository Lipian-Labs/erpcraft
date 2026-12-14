// SPDX-License-Identifier: AGPL-3.0-only
//! The operations, one file each: `create`, `read`, `change` (replace and update), `delete` and
//! `list`, with the little they share in `support`. Each builds the record type's shape, checks
//! the policy and the key, asks the permission before any data is reached, does its work on the
//! caller's connection and writes the audit row there; none opens or commits a transaction.

mod change;
mod create;
mod delete;
mod link_ids;
mod list;
mod read;
mod support;

pub(crate) use change::{ChangeKind, change};
pub(crate) use create::create;
pub(crate) use delete::delete;
pub(crate) use list::list;
pub(crate) use read::read;
pub(crate) use support::stored;
