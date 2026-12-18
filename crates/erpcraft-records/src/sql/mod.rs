// SPDX-License-Identifier: AGPL-3.0-only
//! The SQL of the generic operations, as pure functions of a `Shape`: the text of the reads
//! (`select`) and writes (`write`), binding values (`bind`), a list's field filters as
//! conditions (`filter`) and reading rows back into records (`decode`). Identifiers only from
//! the checked schema, every value a parameter.

mod bind;
mod decode;
mod filter;
mod select;
mod write;

pub(crate) use bind::{SqlValue, bind_all};
pub(crate) use decode::{columns_width, read_columns, read_micros, read_record};
pub(crate) use filter::{FieldConditions, bind_filters, field_conditions};
pub(crate) use select::{
    PageParams, lock_record, select_by_id, select_id_by_name, select_name_by_id, select_page,
    select_rows, select_single, select_single_links,
};
pub(crate) use write::{
    Changes, DeleteIf, NameValue, delete_record, delete_rows, insert_record, insert_row,
    update_record,
};
