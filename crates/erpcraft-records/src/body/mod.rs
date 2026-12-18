// SPDX-License-Identifier: AGPL-3.0-only
//! Bodies checked before the database sees them, with no I/O: each value against its field
//! (`value`, `date`), the whole body against its record type (`check`), the `id` and `name`
//! keys, the field naming rule and the body of a partial update (`identity`), the link ids a
//! body sends back (`links`), and what a numbering series takes from a body (`series`).

mod check;
mod date;
mod identity;
mod links;
mod series;
mod value;

pub(crate) use check::{CheckedBody, check_body, detail, rows_json};
pub(crate) use date::is_iso_date;
pub(crate) use identity::{Identity, check_identity, field_name, merge, same};
pub(crate) use series::{NEEDED_BY_SERIES, series_fields, series_needs};
pub(crate) use value::Checked;
