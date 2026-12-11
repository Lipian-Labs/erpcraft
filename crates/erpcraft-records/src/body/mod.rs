// SPDX-License-Identifier: AGPL-3.0-only
//! Bodies checked before the database sees them, with no I/O: each value against its field
//! (`value`, `date`), the whole body against its record type (`check`), and the `id` and `name`
//! keys, the field naming rule and the body of a partial update (`identity`).

mod check;
mod date;
mod identity;
mod value;

pub(crate) use check::{CheckedBody, check_body, detail, rows_json};
pub(crate) use identity::{Identity, check_identity, field_name, merge, same, writable_rows};
pub(crate) use value::Checked;
