// SPDX-License-Identifier: AGPL-3.0-only
//! The small types the operations take and give: who asks ([`Scope`]), which record ([`Key`]),
//! a record as stored ([`Stored`]), and a page of a list ([`PageRequest`], [`Page`]).

use erpcraft_api::Record;
use erpcraft_auth::Principal;

/// Who asks, and for which record type.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    /// The user asking, and the tenant every query is limited to.
    pub principal: Principal,
    /// The record type, by its name in the schema (`company`, not `companies`).
    pub record_type: &'a str,
}

/// How a request names one record.
#[derive(Debug, Clone, Copy)]
pub enum Key<'a> {
    /// By its name, unique within the tenant; turned into the id once.
    Name(&'a str),
    /// By its numeric id.
    Id(i64),
    /// The tenant's one record of a single record type.
    Single,
}

/// A record as it is stored, in the shape it travels.
#[derive(Debug)]
pub struct Stored {
    /// The record's id; `None` for a single record type's record, which has none.
    pub id: Option<i64>,
    /// The record: `id`, `name` (left out for a single record type) and every field of the
    /// definition, absent values as `null`.
    pub record: Record,
}

/// Which page of a list.
#[derive(Debug, Clone, Copy)]
pub struct PageRequest<'a> {
    /// Where the page starts: the `next_cursor` of the page before; `None` for the first page.
    pub cursor: Option<&'a str>,
    /// How many records at most, from 1 to `erpcraft_api::MAX_LIMIT`.
    pub limit: u32,
}

/// One page of a list, in id order.
#[derive(Debug)]
pub struct Page {
    /// The records, as [`Stored::record`] gives them.
    pub records: Vec<Record>,
    /// The cursor of the next page; `None` when no more records follow.
    pub next_cursor: Option<String>,
}
