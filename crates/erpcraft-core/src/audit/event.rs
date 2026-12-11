// SPDX-License-Identifier: AGPL-3.0-only
//! [`Event`]: one operation on one record, with the record before and after it, and
//! [`Operation`], the name the audit row stores.
//!
//! Each operation carries exactly the sides it has: a create has no "before", a delete no
//! "after", so a diff can never be asked for with a side missing.

use serde::{Deserialize, Serialize};

/// A record's field values by field name, as the API carries them: a child table is an array of
/// row objects, a missing key and `null` both mean "no value".
pub type Values = serde_json::Map<String, serde_json::Value>;

/// One side of an event: the record's name and its field values.
#[derive(Debug, Clone, Copy)]
pub struct Record<'v> {
    /// The record's name at that moment.
    pub name: &'v str,
    /// Its field values.
    pub values: &'v Values,
}

/// What happened to a record.
#[derive(Debug, Clone, Copy)]
pub enum Event<'v> {
    /// The record was created.
    Create(Record<'v>),
    /// The record was saved with new values.
    Change {
        /// As it was.
        old: Record<'v>,
        /// As it is now.
        new: Record<'v>,
    },
    /// The record was deleted.
    Delete(Record<'v>),
    /// The record was submitted.
    Submit {
        /// As it was.
        old: Record<'v>,
        /// As it is now.
        new: Record<'v>,
    },
    /// The record was cancelled.
    Cancel {
        /// As it was.
        old: Record<'v>,
        /// As it is now.
        new: Record<'v>,
    },
}

impl<'v> Event<'v> {
    /// The operation, as the audit row names it.
    pub fn operation(&self) -> Operation {
        match self {
            Self::Create(_) => Operation::Create,
            Self::Change { .. } => Operation::Change,
            Self::Delete(_) => Operation::Delete,
            Self::Submit { .. } => Operation::Submit,
            Self::Cancel { .. } => Operation::Cancel,
        }
    }

    /// The record before the operation, if it existed.
    pub fn before(&self) -> Option<Record<'v>> {
        match *self {
            Self::Create(_) => None,
            Self::Delete(old)
            | Self::Change { old, .. }
            | Self::Submit { old, .. }
            | Self::Cancel { old, .. } => Some(old),
        }
    }

    /// The record after the operation, if it still exists.
    pub fn after(&self) -> Option<Record<'v>> {
        match *self {
            Self::Delete(_) => None,
            Self::Create(new)
            | Self::Change { new, .. }
            | Self::Submit { new, .. }
            | Self::Cancel { new, .. } => Some(new),
        }
    }

    /// The record's name as the operation leaves it (as it was, for a delete).
    pub fn name(&self) -> &'v str {
        match *self {
            Self::Delete(old) => old.name,
            Self::Create(new)
            | Self::Change { new, .. }
            | Self::Submit { new, .. }
            | Self::Cancel { new, .. } => new.name,
        }
    }
}

/// The operations the audit log records, stored by [`Operation::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// A new record.
    Create,
    /// A saved change.
    Change,
    /// A deleted record.
    Delete,
    /// A submitted record.
    Submit,
    /// A cancelled record.
    Cancel,
}

impl Operation {
    /// Every operation, in the order above.
    pub const ALL: [Self; 5] =
        [Self::Create, Self::Change, Self::Delete, Self::Submit, Self::Cancel];

    /// The stored name: `create`, `change`, `delete`, `submit` or `cancel`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Change => "change",
            Self::Delete => "delete",
            Self::Submit => "submit",
            Self::Cancel => "cancel",
        }
    }

    /// The operation stored as `text`, if it is one.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|operation| operation.as_str() == text)
    }
}
