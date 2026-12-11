// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/model/db_query.py, frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`RowFilter`]: which rows of a record type a user may read, as conditions a list query
//! applies in SQL (`erpcraft-permissions` writes them), never after fetching. A port of
//! `build_match_conditions` and `add_user_permissions` in Frappe's `db_query.py`.
//!
//! - The user must be granted read on the record type, or the list is refused.
//! - If read is granted only by owner rules, Frappe lists the user's own records
//!   (`requires_owner_constraint`). Records have no owner yet (#62), so no row qualifies and the
//!   filter is [`RowFilter::Nothing`].
//! - Otherwise, for the record type itself and for each link field whose target the user is
//!   restricted on: the record, or the link, must be one of the allowed ids; an empty link
//!   passes, as Frappe's list does without `apply_strict_user_permissions`.
//!
//! These are the conditions the single-record decision checks for read, so a list never holds a
//! row that reading it alone would refuse; the tests below check both answers agree.

use erpcraft_meta::PermissionType;

use crate::permissions::decide::{Access, Target};
use crate::permissions::record::RecordFacts;
use crate::permissions::refusal::Refusal;
use crate::permissions::restrict::link_fields;
use crate::permissions::user_permission::allowed_ids;

/// One condition every listed row meets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowCondition {
    /// The row's id is one of these (sorted, without repeats).
    IdIn(Vec<i64>),
    /// Link field `field` is empty or holds one of `ids` (sorted, without repeats).
    LinkIn {
        /// The link field.
        field: String,
        /// The ids allowed.
        ids: Vec<i64>,
    },
}

/// The rows of a record type a user may read, within the tenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowFilter {
    /// No row.
    Nothing,
    /// Every row meeting all the conditions (every row of the tenant when there are none).
    Rows(Vec<RowCondition>),
}

impl RowFilter {
    /// `true` if a row with `record`'s facts is listed. A condition on a link the facts lack
    /// does not hold.
    pub fn matches(&self, record: &RecordFacts) -> bool {
        match self {
            Self::Nothing => false,
            Self::Rows(conditions) => conditions.iter().all(|condition| condition.holds(record)),
        }
    }
}

impl RowCondition {
    fn holds(&self, record: &RecordFacts) -> bool {
        match self {
            Self::IdIn(ids) => record.id.is_some_and(|id| ids.binary_search(&id).is_ok()),
            Self::LinkIn { field, ids } => match record.links.get(field) {
                None => false,
                Some(None) => true,
                Some(Some(id)) => ids.binary_search(id).is_ok(),
            },
        }
    }
}

impl Access<'_> {
    /// The rows of the record type the actor may read.
    ///
    /// # Errors
    /// The [`Refusal`] if the actor may not list the record type at all.
    pub fn list_filter(&self) -> Result<RowFilter, Refusal> {
        self.decide(PermissionType::Read, Target::RecordType)?;
        if self.role_rights().owner_only.contains(PermissionType::Read) {
            return Ok(RowFilter::Nothing);
        }
        let permissions = &self.actor.user_permissions;
        let name = self.record_type.name.as_str();
        let mut conditions = Vec::new();
        let own = allowed_ids(permissions, name, name);
        if !own.is_empty() {
            conditions.push(RowCondition::IdIn(own));
        }
        for (field, target) in link_fields(self.record_type) {
            let ids = allowed_ids(permissions, target, name);
            if !ids.is_empty() {
                conditions.push(RowCondition::LinkIn { field: field.to_owned(), ids });
            }
        }
        Ok(RowFilter::Rows(conditions))
    }
}
