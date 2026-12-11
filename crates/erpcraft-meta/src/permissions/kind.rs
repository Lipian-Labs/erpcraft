// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/docperm/docperm.json,
// frappe/permissions.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`PermissionType`]: what a permission rule may allow, Frappe's `ptype`s.
//!
//! Frappe's DocPerm has fourteen rights (`std_rights` in `permissions.py`). ERPCraft keeps the
//! nine that act on records and lists. Left out until what they guard exists: `select` (picking
//! a record in a link field without reading it), `print`, `email`, `share`, `import`, and
//! `mask`.

use serde::{Deserialize, Serialize};

/// One thing a role may be allowed to do to the records of a record type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionType {
    /// See a record, and list the records of the type.
    Read,
    /// Change a record that exists.
    Write,
    /// Make a new record.
    Create,
    /// Delete a record.
    Delete,
    /// Submit a record, which makes it final (only for a submittable record type).
    Submit,
    /// Cancel a submitted record (only for a submittable record type).
    Cancel,
    /// Make an amended copy of a cancelled record (only for a submittable record type).
    Amend,
    /// See the record type's reports.
    Report,
    /// Export the records of the type.
    Export,
}

impl PermissionType {
    /// Every permission type, in Frappe's order.
    pub const ALL: [Self; 9] = [
        Self::Read,
        Self::Write,
        Self::Create,
        Self::Delete,
        Self::Submit,
        Self::Cancel,
        Self::Amend,
        Self::Report,
        Self::Export,
    ];

    /// The name Frappe gives it, which is also the column of the stored permission rules.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Create => "create",
            Self::Delete => "delete",
            Self::Submit => "submit",
            Self::Cancel => "cancel",
            Self::Amend => "amend",
            Self::Report => "report",
            Self::Export => "export",
        }
    }

    /// `true` for the operations only a submittable record type has.
    pub fn needs_submittable(self) -> bool {
        matches!(self, Self::Submit | Self::Cancel | Self::Amend)
    }

    /// The operation's bit in a [`crate::PermissionSet`].
    pub(crate) fn bit(self) -> u16 {
        match self {
            Self::Read => 0b0_0000_0001,
            Self::Write => 0b0_0000_0010,
            Self::Create => 0b0_0000_0100,
            Self::Delete => 0b0_0000_1000,
            Self::Submit => 0b0_0001_0000,
            Self::Cancel => 0b0_0010_0000,
            Self::Amend => 0b0_0100_0000,
            Self::Report => 0b0_1000_0000,
            Self::Export => 0b1_0000_0000,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_type_has_its_own_bit_and_name() {
        let bits: HashSet<u16> = PermissionType::ALL.iter().map(|kind| kind.bit()).collect();
        let names: HashSet<&str> = PermissionType::ALL.iter().map(|kind| kind.as_str()).collect();
        assert_eq!(bits.len(), PermissionType::ALL.len());
        assert_eq!(names.len(), PermissionType::ALL.len());
        assert!(bits.iter().all(|bit| bit.count_ones() == 1));
    }

    #[test]
    fn serde_names_are_frappe_names() {
        for kind in PermissionType::ALL {
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{}\"", kind.as_str()));
        }
    }
}
