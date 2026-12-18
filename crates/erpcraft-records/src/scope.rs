// SPDX-License-Identifier: AGPL-3.0-only
//! The small types the operations take and give: who asks ([`Scope`]), which record ([`Key`]),
//! which record a write changes and the version it expects ([`WriteTarget`]), a record as stored
//! ([`Stored`]), and a page of a list ([`PageRequest`], [`Page`]).

use erpcraft_api::{FieldFilter, Record, RecordVersion};
use erpcraft_auth::{AgentKeyId, Principal};

/// Who asks, and for which record type.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    /// The user asking, and the tenant every query is limited to.
    pub principal: Principal,
    /// The agent key the request came through, if any. It changes nothing about what the user may
    /// do; the audit row of a change names it next to the user.
    pub agent: Option<AgentKeyId>,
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

impl<'a> Key<'a> {
    /// A write to this record made only if it still has version `expected`; `None` checks
    /// nothing, as a plain [`Key`] does.
    pub fn expecting(self, expected: Option<&'a RecordVersion>) -> WriteTarget<'a> {
        WriteTarget { key: self, expected }
    }
}

/// The record a replace, update or delete changes, and the version the caller expects it to
/// have. With a version, the write is made only if the record still has it, compared under the
/// row's lock once the permission checks have passed and before anything is changed or
/// validated; otherwise it fails with [`crate::RecordError::PreconditionFailed`]. A [`Key`]
/// converts into a target that expects nothing.
#[derive(Debug, Clone, Copy)]
pub struct WriteTarget<'a> {
    /// The record.
    pub key: Key<'a>,
    /// The version it must still have; `None` to check nothing.
    pub expected: Option<&'a RecordVersion>,
}

impl<'a> From<Key<'a>> for WriteTarget<'a> {
    fn from(key: Key<'a>) -> Self {
        Self { key, expected: None }
    }
}

/// A record as it is stored, in the shape it travels.
#[derive(Debug)]
pub struct Stored {
    /// The record's id; `None` for a single record type's record, which has none.
    pub id: Option<i64>,
    /// The record: `id`, `name` (left out for a single record type) and every field of the
    /// definition, absent values as `null`, and, when the record type has link fields, their
    /// ids in `_links` (`erpcraft_api::LINKS_KEY`; each row has its own).
    pub record: Record,
    /// Its version, read with the record in the caller's transaction: it changes on every
    /// stored change of the record, child rows included, and never repeats. Send it back in
    /// [`WriteTarget::expected`] (on the wire, `If-Match`). It covers the record's own stored
    /// state only: a linked record's rename changes the names `record` shows, not the version;
    /// a write that sends `record`'s `_links` back links to the records read, whatever they are
    /// called by then.
    pub version: RecordVersion,
}

/// Which page of a list.
#[derive(Debug, Clone, Copy)]
pub struct PageRequest<'a> {
    /// Where the page starts: the `next_cursor` of the page before; `None` for the first page.
    pub cursor: Option<&'a str>,
    /// How many records at most, from 1 to `erpcraft_api::MAX_LIMIT`.
    pub limit: u32,
    /// Conditions every record of the list meets (`crate::Filterable` says which are taken);
    /// empty for every record the caller may read. The cursor is the last id of the page
    /// before, whatever the filters: sent with other filters, the list goes on after that id
    /// with the new ones.
    pub filters: &'a [FieldFilter],
}

/// One page of a list, in id order.
#[derive(Debug)]
pub struct Page {
    /// The records, as [`Stored::record`] gives them.
    pub records: Vec<Record>,
    /// The cursor of the next page; `None` when no more records follow.
    pub next_cursor: Option<String>,
}
