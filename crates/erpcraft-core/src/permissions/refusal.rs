// SPDX-License-Identifier: AGPL-3.0-only
//! [`Refusal`]: why a permission decision said no.
//!
//! The reasons are for the log and for tests. What a client is shown is the server's business
//! (#65); the texts here name no record and no value, only fields and record types, which the
//! client already knows.

use thiserror::Error;

/// Why a user may not do something.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refusal {
    /// None of the user's roles has a rule granting the operation on the record type (deny by
    /// default: no rule, no access).
    #[error("no role of the user's grants this on the record type")]
    NoRule,
    /// Submit, cancel or amend on a record type that is not submittable.
    #[error("the record type is not submittable")]
    NotSubmittable,
    /// The operation acts on one record, and was asked about the record type alone.
    #[error("this operation is decided for one record, not for the record type")]
    RecordNeeded,
    /// Only the record's owner may do this, and the record's owner is not known (records have
    /// no owner yet, #62).
    #[error("only the owner may do this, and the record's owner is not known")]
    OwnerUnknown,
    /// Only the record's owner may do this, and the user is not the owner.
    #[error("only the owner may do this")]
    NotOwner,
    /// The user's user permissions on the record type allow other records, not this one.
    #[error("the user's user permissions do not allow this record")]
    RestrictedRecord,
    /// The record links, in `field`, to a record the user's user permissions do not allow.
    #[error("the record links in field `{field}` to a record the user may not see")]
    RestrictedLink {
        /// The link field.
        field: String,
    },
    /// The decision needs the value of link field `field`, and it was not given.
    #[error("the value of link field `{field}` was not loaded")]
    LinkNotLoaded {
        /// The link field.
        field: String,
    },
}
