// SPDX-License-Identifier: AGPL-3.0-only
//! The generic operations' work on the caller's connection: reading records (`load`), turning
//! link names into ids (`links`), writing (`write`) with the database's refusals mapped
//! (`db_error`), the permission check and audit row (`guard`), a write's second check with its
//! links refused alike whether missing or not allowed (`link_guard`), and names taken from a
//! numbering series (`series`).

mod db_error;
mod guard;
mod link_guard;
mod links;
mod load;
mod series;
mod write;

pub(crate) use guard::{allow, allow_type, audit};
pub(crate) use link_guard::{LinkCheck, allow_links};
pub(crate) use links::{Resolved, resolve};
pub(crate) use load::{
    Loaded, attach_rows, load_record, load_single, lock, record_id, reload, single_facts,
};
pub(crate) use series::{SeriesPlan, prepare_series};
pub(crate) use write::{NewName, Update, delete, insert, update, write_rows};
