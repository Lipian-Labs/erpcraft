// SPDX-License-Identifier: AGPL-3.0-only
//! The generic operations' work on the caller's connection: reading records (`load`), turning
//! link names into ids (`links`), writing (`write`) with the database's refusals mapped
//! (`db_error`), and the permission check and audit row (`guard`).

mod db_error;
mod guard;
mod links;
mod load;
mod write;

pub(crate) use guard::{allow, allow_type, audit};
pub(crate) use links::{Resolved, resolve};
pub(crate) use load::{
    attach_rows, load_record, load_single, lock, record_id, reload, single_facts,
};
pub(crate) use write::{NewName, Update, delete, insert, update, write_rows};
