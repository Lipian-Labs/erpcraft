// SPDX-License-Identifier: AGPL-3.0-only
//! [`PermissionSet`]: a small set of [`PermissionType`]s, one bit each.
//!
//! It reads and writes as a list of names (`["read", "write"]`), so definitions in files stay
//! readable, and costs two bytes in memory.

use serde::{Deserialize, Serialize};

use crate::permissions::kind::PermissionType;

/// A set of permission types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(from = "Vec<PermissionType>", into = "Vec<PermissionType>")]
pub struct PermissionSet(u16);

impl PermissionSet {
    /// The empty set.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Every permission type.
    pub fn all() -> Self {
        Self::of(&PermissionType::ALL)
    }

    /// The set holding `kinds`.
    pub fn of(kinds: &[PermissionType]) -> Self {
        kinds.iter().fold(Self::empty(), |set, kind| set.with(*kind))
    }

    /// `true` if `kind` is in the set.
    pub fn contains(self, kind: PermissionType) -> bool {
        self.0 & kind.bit() != 0
    }

    /// `true` if the set holds nothing.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The set with `kind` added.
    #[must_use]
    pub fn with(self, kind: PermissionType) -> Self {
        Self(self.0 | kind.bit())
    }

    /// The set with `kind` taken out.
    #[must_use]
    pub fn without(self, kind: PermissionType) -> Self {
        Self(self.0 & !kind.bit())
    }

    /// Everything in either set.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// What this set holds and `other` does not.
    #[must_use]
    pub fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// The members, in [`PermissionType::ALL`] order.
    pub fn iter(self) -> impl Iterator<Item = PermissionType> {
        PermissionType::ALL.into_iter().filter(move |kind| self.contains(*kind))
    }
}

impl From<Vec<PermissionType>> for PermissionSet {
    fn from(kinds: Vec<PermissionType>) -> Self {
        Self::of(&kinds)
    }
}

impl From<PermissionSet> for Vec<PermissionType> {
    fn from(set: PermissionSet) -> Self {
        set.iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PermissionType::{Create, Delete, Export, Read, Write};

    #[test]
    fn holds_what_was_put_in_and_nothing_else() {
        let set = PermissionSet::of(&[Read, Write]);
        assert!(set.contains(Read) && set.contains(Write));
        assert!(!set.contains(Create));
        assert_eq!(set.iter().collect::<Vec<_>>(), [Read, Write]);
    }

    #[test]
    fn set_operations() {
        let left = PermissionSet::of(&[Read, Write, Delete]);
        let right = PermissionSet::of(&[Write, Export]);
        assert_eq!(left.union(right), PermissionSet::of(&[Read, Write, Delete, Export]));
        assert_eq!(left.difference(right), PermissionSet::of(&[Read, Delete]));
        assert_eq!(left.without(Read), PermissionSet::of(&[Write, Delete]));
        assert!(PermissionSet::empty().is_empty());
        assert_eq!(PermissionSet::all().iter().count(), PermissionType::ALL.len());
    }

    #[test]
    fn reads_and_writes_as_a_list_of_names() {
        let set = PermissionSet::of(&[Write, Read]);
        let json = serde_json::to_string(&set).unwrap();
        assert_eq!(json, r#"["read","write"]"#);
        assert_eq!(serde_json::from_str::<PermissionSet>(&json).unwrap(), set);
    }
}
