// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! The decision: may this user do this to this record, or to this record type. A port of
//! Frappe's `has_permission` and `get_doc_permissions`, in their order:
//!
//! 1. The roles' rights (`get_role_permissions`, the `role_rights` module): no rule granting
//!    the operation, no access.
//! 2. Submit, cancel and amend only on a submittable record type (`has_permission` refuses
//!    submit on a type that is not; `get_doc_permissions` clears it). ERPCraft refuses all three.
//! 3. For one record, a right only owner rules grant needs the user to own it (the `if_owner`
//!    override in `get_doc_permissions`).
//! 4. For one record, the user permissions (`has_user_permission`, the `restrict` module). As in
//!    `get_doc_permissions`, an owner whose user permissions fail keeps only the owner rights.
//!
//! Left out of Frappe's: the `Administrator` user, who bypasses everything (ERPCraft has no user
//! above the rules, and the System Manager gets its rights from rules like any role), document
//! sharing, the `select` fallback to read, and controller hooks (`has_controller_permissions`,
//! which can only refuse; record types with such checks will add them after this decision).
//!
//! Asked about the record type alone, Frappe answers for any right. ERPCraft answers only for
//! the rights that act on a list (read, report, export), whose rows the list filter then limits;
//! the rest act on one record and are refused as [`Refusal::RecordNeeded`], so a change can
//! never be allowed without its record's user permissions being checked. Create is decided on
//! the new record's facts (no id, its link values), as Frappe checks the new document.

use erpcraft_meta::{PermissionRule, PermissionSet, PermissionType, RecordType};

use crate::permissions::record::RecordFacts;
use crate::permissions::refusal::Refusal;
use crate::permissions::restrict::check_user_permissions;
use crate::permissions::role_rights::RoleRights;
use crate::permissions::roles::UserRoles;
use crate::permissions::user_permission::UserPermission;

/// Who asks: a user, the roles they act with and their user permissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    /// The user's id.
    pub user_id: i64,
    /// Their roles ([`UserRoles::new`]: none if the user is disabled).
    pub roles: UserRoles,
    /// Their user permissions, on every record type.
    pub user_permissions: Vec<UserPermission>,
}

/// What a decision is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'r> {
    /// The record type as a whole: listing, reporting, exporting.
    RecordType,
    /// One record, stored or being created.
    Record(&'r RecordFacts),
}

/// Everything a decision about one record type reads: the actor, the record type and the
/// tenant's rules for it.
#[derive(Debug, Clone, Copy)]
pub struct Access<'a> {
    /// Who asks.
    pub actor: &'a Actor,
    /// The record type, from the checked schema.
    pub record_type: &'a RecordType,
    /// The tenant's rules for this record type, and no other's.
    pub rules: &'a [PermissionRule],
}

/// What the actor's roles grant on a record type as a whole, for a UI that shows or hides its
/// screens and buttons (Frappe's `get_role_permissions`, with `get_doc_permissions`' clearing of
/// submit, cancel and amend on a type that is not submittable). Not a decision: a right here is
/// still decided record by record, and a granted one can be refused for one record (its user
/// permissions, or an owner rule on a record the actor does not own).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeRights {
    /// Every right some rule of one of the actor's roles grants on the type.
    pub granted: PermissionSet,
    /// The granted rights only owner rules grant: held on the actor's own records only.
    pub owner_only: PermissionSet,
}

/// Whether the owner of a record is the actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ownership {
    Owner,
    NotOwner,
    Unknown,
}

impl Access<'_> {
    /// May the actor do `operation` to `target`?
    ///
    /// # Errors
    /// The [`Refusal`] saying why not.
    pub fn decide(&self, operation: PermissionType, target: Target<'_>) -> Result<(), Refusal> {
        let rights = self.role_rights();
        if !rights.granted.contains(operation) {
            return Err(Refusal::NoRule);
        }
        if operation.needs_submittable() && !self.record_type.submittable {
            return Err(Refusal::NotSubmittable);
        }
        let owner_only = rights.owner_only.contains(operation);
        match target {
            Target::RecordType => decide_for_type(operation, owner_only),
            Target::Record(record) => self.decide_for_record(record, owner_only),
        }
    }

    /// What the actor's roles grant on the record type as a whole ([`TypeRights`]): submit,
    /// cancel and amend never on a type that is not submittable, as [`Access::decide`] refuses
    /// them there.
    pub fn type_rights(&self) -> TypeRights {
        use PermissionType::{Amend, Cancel, Submit};
        let rights = self.role_rights();
        let unsupported = if self.record_type.submittable {
            PermissionSet::empty()
        } else {
            PermissionSet::of(&[Submit, Cancel, Amend])
        };
        TypeRights {
            granted: rights.granted.difference(unsupported),
            owner_only: rights.owner_only.difference(unsupported),
        }
    }

    /// What the actor's roles grant on the record type.
    pub(crate) fn role_rights(&self) -> RoleRights {
        RoleRights::of(&self.actor.roles, self.rules)
    }

    fn decide_for_record(&self, record: &RecordFacts, owner_only: bool) -> Result<(), Refusal> {
        let ownership = match record.owner {
            None => Ownership::Unknown,
            Some(owner) if owner == self.actor.user_id => Ownership::Owner,
            Some(_) => Ownership::NotOwner,
        };
        match (owner_only, ownership) {
            (true, Ownership::Unknown) => return Err(Refusal::OwnerUnknown),
            (true, Ownership::NotOwner) => return Err(Refusal::NotOwner),
            _ => {}
        }
        let restricted =
            check_user_permissions(&self.actor.user_permissions, self.record_type, record);
        match restricted {
            // `get_doc_permissions`: failing user permissions leave an owner the owner rights.
            Err(_) if owner_only => Ok(()),
            other => other,
        }
    }
}

fn decide_for_type(operation: PermissionType, owner_only: bool) -> Result<(), Refusal> {
    use PermissionType::{Export, Read, Report};
    if !matches!(operation, Read | Report | Export) {
        return Err(Refusal::RecordNeeded);
    }
    // `get_role_permissions`: an owner-only right stays granted on the type for read only, so
    // the user can list (the list then shows owned records only); report and export are then
    // decided record by record.
    if owner_only && operation != Read {
        return Err(Refusal::RecordNeeded);
    }
    Ok(())
}
