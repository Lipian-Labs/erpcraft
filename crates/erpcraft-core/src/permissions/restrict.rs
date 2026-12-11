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
//! - Child rows are not checked (see the `record` module).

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
    for (field, target) in link_fields(record_type) {
        let allowed = allowed_ids(permissions, target, &record_type.name);
        if allowed.is_empty() {
            continue;
        }
        let Some(value) = record.links.get(field) else {
            return Err(Refusal::LinkNotLoaded { field: field.to_owned() });
        };
        if let Some(id) = value
            && allowed.binary_search(id).is_err()
        {
            return Err(Refusal::RestrictedLink { field: field.to_owned() });
        }
    }
    Ok(())
}
