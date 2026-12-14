// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Whether a user's user permissions let them reach one record: a port of Frappe's
//! `has_user_permission`.
//!
//! - Step 1, the record type itself: if the user is restricted to some of its records, the
//!   record must be one of them. A record being created has no id yet, so it is refused, as
//!   Frappe refuses a document with no name (`not docname`). Frappe's tree case (creating under
//!   an allowed parent) is left out: ERPCraft has no tree record types yet.
//! - Step 2, every link field: if the user is restricted on the linked record type, a link must
//!   hold an allowed record. An empty link passes, as in Frappe without its system setting
//!   `apply_strict_user_permissions`, which ERPCraft does not have. Frappe's per-field
//!   `ignore_user_permissions` is left out, so every link field counts.
//! - Child rows: a decision about a record does not read its rows' links (see the `record`
//!   module). A write asks about each link its rows hold with [`row_link_allowed`], by step 2's
//!   rule, as Frappe runs `check_user_permission_on_link_fields` over `doc.get_all_children()`:
//!   the restrictions are the ones that apply on the parent's record type.
//!
//! Step 2 is also given on its own, as [`link_restrictions`], for a reader that shows stored link
//! values without a whole record to decide on: a record's history hides an old link value the
//! user's user permissions would refuse (`erpcraft-audit`), by the same rule.

use erpcraft_meta::{FieldKind, RecordType};

use crate::permissions::record::RecordFacts;
use crate::permissions::refusal::Refusal;
use crate::permissions::user_permission::{UserPermission, allowed_ids};

/// The link fields of `record_type`, as `(field, target)`.
pub(crate) fn link_fields(record_type: &RecordType) -> impl Iterator<Item = (&str, &str)> {
    record_type.fields().filter_map(|field| match &field.kind {
        FieldKind::Link { target } => Some((field.name.as_str(), target.as_str())),
        _ => None,
    })
}

/// A link field a user's user permissions restrict: the ids it may hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRestriction {
    /// The link field's name.
    pub field: String,
    /// The record type it links to.
    pub target: String,
    /// The ids of `target` it may hold, sorted and without repeats; never empty.
    pub allowed: Vec<i64>,
}

impl LinkRestriction {
    /// `true` if the link may hold the record `id`.
    pub fn allows(&self, id: i64) -> bool {
        self.allowed.binary_search(&id).is_ok()
    }
}

/// The link fields of `record_type` that `permissions` restrict, in form order: step 2 of
/// [`check_user_permissions`]. A link field not listed may hold any value, and an empty link
/// always passes.
pub fn link_restrictions(
    permissions: &[UserPermission],
    record_type: &RecordType,
) -> Vec<LinkRestriction> {
    link_fields(record_type)
        .filter_map(|(field, target)| {
            let allowed = allowed_ids(permissions, target, &record_type.name);
            let restricted = !allowed.is_empty();
            restricted.then(|| LinkRestriction {
                field: field.to_owned(),
                target: target.to_owned(),
                allowed,
            })
        })
        .collect()
}

/// `true` if `permissions` let a child row of a record of `record_type` link to the record `id`
/// of record type `target`: step 2 of [`check_user_permissions`] for a row's link. As in Frappe,
/// the restrictions that count are those applying on the parent's record type, not on the
/// child's; a user not restricted on `target` there may link to any of its records.
pub fn row_link_allowed(
    permissions: &[UserPermission],
    record_type: &RecordType,
    (target, id): (&str, i64),
) -> bool {
    let allowed = allowed_ids(permissions, target, &record_type.name);
    allowed.is_empty() || allowed.binary_search(&id).is_ok()
}

/// `Ok` if `permissions` let the user reach `record`, a record of `record_type`.
///
/// # Errors
/// [`Refusal::RestrictedRecord`], [`Refusal::RestrictedLink`], or [`Refusal::LinkNotLoaded`]
/// when `record` lacks a link value the check needs.
pub(crate) fn check_user_permissions(
    permissions: &[UserPermission],
    record_type: &RecordType,
    record: &RecordFacts,
) -> Result<(), Refusal> {
    if permissions.is_empty() {
        return Ok(());
    }
    let own = allowed_ids(permissions, &record_type.name, &record_type.name);
    if !own.is_empty() && !record.id.is_some_and(|id| own.binary_search(&id).is_ok()) {
        return Err(Refusal::RestrictedRecord);
    }
    for restriction in link_restrictions(permissions, record_type) {
        let Some(value) = record.links.get(&restriction.field) else {
            return Err(Refusal::LinkNotLoaded { field: restriction.field });
        };
        if let Some(id) = value
            && !restriction.allows(*id)
        {
            return Err(Refusal::RestrictedLink { field: restriction.field });
        }
    }
    Ok(())
}
