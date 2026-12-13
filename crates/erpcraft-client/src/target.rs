// SPDX-License-Identifier: AGPL-3.0-only
//! Which record a write is about and the version it expects ([`WriteTarget`]), and a record read
//! with its version ([`Versioned`]). The server sends a record's version as the `ETag` of every
//! answer that carries one record; a write that states it back (`If-Match`) is refused with
//! `412 PRECONDITION_FAILED`, changing nothing, when the record has changed since.

use erpcraft_api::RecordVersion;

use crate::path::RecordRef;

/// The record a replace, update or delete is about, and the version it expects the record to
/// have. A [`RecordRef`] alone converts into one that expects nothing (no `If-Match`: the write
/// is not checked), so `client.update(path, RecordRef::Name("Acme"), &changes)` still reads as
/// before; [`RecordRef::expecting`] adds the version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteTarget<'a> {
    /// The record, by name or id.
    pub record: RecordRef<'a>,
    /// The version the record must still have (`If-Match`); `None` writes whatever it has.
    pub expected: Option<&'a RecordVersion>,
}

impl<'a> From<RecordRef<'a>> for WriteTarget<'a> {
    fn from(record: RecordRef<'a>) -> Self {
        Self { record, expected: None }
    }
}

impl<'a> RecordRef<'a> {
    /// This record, written only if it still has version `expected` (when one is given).
    pub fn expecting(self, expected: Option<&'a RecordVersion>) -> WriteTarget<'a> {
        WriteTarget { record: self, expected }
    }

    /// The record by its id when the caller has one, else by `name`.
    pub fn id_or_name(id: Option<i64>, name: &'a str) -> Self {
        id.map_or(Self::Name(name), Self::Id)
    }
}

/// A record as read, with its version.
#[derive(Debug, Clone, PartialEq)]
pub struct Versioned<T> {
    /// The record.
    pub data: T,
    /// Its version, from the answer's `ETag`, to state back on a write
    /// ([`RecordRef::expecting`]); `None` when the server sent none (one older than versions)
    /// or one that is not a single strong tag.
    pub version: Option<RecordVersion>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_ref_alone_expects_nothing() {
        let target = WriteTarget::from(RecordRef::Name("Acme"));
        assert_eq!(target, WriteTarget { record: RecordRef::Name("Acme"), expected: None });
    }

    #[test]
    fn a_caller_holding_an_optional_id_a_name_and_a_version_names_its_target() {
        let version = RecordVersion::new("1765612345678901");
        let by_id = RecordRef::id_or_name(Some(7), "Acme").expecting(version.as_ref());
        assert_eq!(by_id.record, RecordRef::Id(7));
        assert_eq!(by_id.expected, version.as_ref());
        let by_name = RecordRef::id_or_name(None, "Acme").expecting(None);
        assert_eq!(by_name, WriteTarget { record: RecordRef::Name("Acme"), expected: None });
    }
}
