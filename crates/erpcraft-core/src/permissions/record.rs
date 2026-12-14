// SPDX-License-Identifier: AGPL-3.0-only
//! [`RecordFacts`]: what a decision about one record reads from it.
//!
//! - `id`: `None` for a record being created, which has none yet.
//! - `owner`: the user who created it. Records have no owner column yet (the audit log, #62,
//!   adds who created a record), so the loader passes `None`, and a right that a rule grants
//!   only to owners (`if_owner`) is refused as [`crate::permissions::Refusal::OwnerUnknown`].
//! - `links`: the value of each of the record type's link fields (the target's id, or `None`
//!   when empty). A link field the decision needs that is missing here refuses the request
//!   rather than passing it, so a loader that forgets a field fails closed.
//!
//! The links of child rows are not read: Frappe checks them for one record but not in lists
//! (`db_query.py` filters on the parent's link fields only), and ERPCraft keeps the two answers
//! the same for a stored record. A write is checked further: each link its rows will hold is
//! asked about on its own (`restrict::row_link_allowed`), so a user cannot link a row to a
//! record their user permissions refuse.

use std::collections::BTreeMap;

/// One record, as a permission decision sees it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecordFacts {
    /// The record's id; `None` while it is being created.
    pub id: Option<i64>,
    /// The id of the user who created it, when known.
    pub owner: Option<i64>,
    /// Each link field's value, by field name.
    pub links: BTreeMap<String, Option<i64>>,
}

impl RecordFacts {
    /// A stored record with `id`, its owner unknown and no link values yet.
    pub fn stored(id: i64) -> Self {
        Self { id: Some(id), ..Self::default() }
    }

    /// A record being created, with no id and no link values yet.
    pub fn new_record() -> Self {
        Self::default()
    }

    /// The facts with link field `field` holding `value`.
    #[must_use]
    pub fn link(mut self, field: &str, value: Option<i64>) -> Self {
        self.links.insert(field.to_owned(), value);
        self
    }

    /// The facts with `owner` as the user who created the record.
    #[must_use]
    pub fn owned_by(mut self, owner: i64) -> Self {
        self.owner = Some(owner);
        self
    }
}
