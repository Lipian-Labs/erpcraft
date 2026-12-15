// SPDX-License-Identifier: AGPL-3.0-only
//! A search result entry read from its BER, without ldap3's `SearchEntry::construct`, which
//! panics on an entry it cannot read. Every value is kept as bytes, so a binary attribute
//! (`objectGUID`) and a text one are read the same way.

use ldap3::ResultEntry;
use ldap3::asn1::{PL, StructureTag};

/// The protocol tag of a search result entry (RFC 4511, `SearchResultEntry ::= [APPLICATION 4]`).
const SEARCH_RESULT_ENTRY: u64 = 4;

/// One entry: its DN and the attributes that came with it. It holds a person's DN and values, so
/// it has no `Debug`.
pub(crate) struct Entry {
    /// The entry's DN, to bind as.
    pub(crate) dn: String,
    attributes: Vec<(String, Vec<Vec<u8>>)>,
}

/// What an attribute holds, for a value that should be there once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum One<'a> {
    /// The entry has no such attribute.
    Absent,
    /// Exactly one value.
    Value(&'a [u8]),
    /// Several values.
    Several,
}

impl Entry {
    /// The entry in `result`, or `None` if it is not a search result entry this crate can read.
    pub(crate) fn read(result: ResultEntry) -> Option<Self> {
        let tag = result.0;
        if tag.id != SEARCH_RESULT_ENTRY {
            return None;
        }
        let mut parts = tag.expect_constructed()?.into_iter();
        let dn = String::from_utf8(parts.next()?.expect_primitive()?).ok()?;
        let attributes = parts
            .next()?
            .expect_constructed()?
            .into_iter()
            .map(attribute)
            .collect::<Option<_>>()?;
        Some(Self { dn, attributes })
    }

    /// Every value of the attribute `name`, compared without regard to case as LDAP does; empty
    /// when the entry has none.
    pub(crate) fn values(&self, name: &str) -> Vec<&[u8]> {
        self.attributes
            .iter()
            .filter(|(attribute, _)| attribute.eq_ignore_ascii_case(name))
            .flat_map(|(_, values)| values.iter().map(Vec::as_slice))
            .collect()
    }

    /// The attribute `name`, for one that should hold one value.
    pub(crate) fn one(&self, name: &str) -> One<'_> {
        match self.values(name).as_slice() {
            [] => One::Absent,
            [value] => One::Value(value),
            _ => One::Several,
        }
    }

    /// An entry made by a test: one value per pair, a name given twice has two values.
    #[cfg(test)]
    pub(crate) fn of(dn: &str, attributes: &[(&str, &[u8])]) -> Self {
        let attributes = attributes
            .iter()
            .map(|(name, value)| ((*name).to_owned(), vec![value.to_vec()]))
            .collect();
        Self { dn: dn.to_owned(), attributes }
    }
}

/// One `PartialAttribute`: its type and its set of values.
fn attribute(tag: StructureTag) -> Option<(String, Vec<Vec<u8>>)> {
    let mut parts = tag.expect_constructed()?.into_iter();
    let name = String::from_utf8(parts.next()?.expect_primitive()?).ok()?;
    let values = match parts.next()?.payload {
        PL::C(values) => values.into_iter().map(StructureTag::expect_primitive).collect(),
        PL::P(_) => None,
    }?;
    Some((name, values))
}

#[cfg(test)]
mod tests {
    use ldap3::asn1::TagClass;

    use super::*;

    fn primitive(bytes: &[u8]) -> StructureTag {
        StructureTag { class: TagClass::Universal, id: 4, payload: PL::P(bytes.to_vec()) }
    }

    fn constructed(id: u64, class: TagClass, inner: Vec<StructureTag>) -> StructureTag {
        StructureTag { class, id, payload: PL::C(inner) }
    }

    fn attribute_tag(name: &str, values: &[&[u8]]) -> StructureTag {
        let values = values.iter().map(|value| primitive(value)).collect();
        constructed(
            16,
            TagClass::Universal,
            vec![primitive(name.as_bytes()), constructed(17, TagClass::Universal, values)],
        )
    }

    fn entry_tag(dn: &str, attributes: Vec<StructureTag>) -> StructureTag {
        constructed(
            4,
            TagClass::Application,
            vec![primitive(dn.as_bytes()), constructed(16, TagClass::Universal, attributes)],
        )
    }

    #[test]
    fn values_are_bytes_and_names_ignore_case() {
        let guid: &[u8] = &[0xff, 0x00, 0x2a];
        let tag = entry_tag(
            "uid=ana,dc=example,dc=com",
            vec![
                attribute_tag("objectGUID", &[guid]),
                attribute_tag("mail", &[b"a@example.com", b"b@example.com"]),
            ],
        );
        let entry = Entry::read(ResultEntry::new(tag)).unwrap();
        assert_eq!(entry.dn, "uid=ana,dc=example,dc=com");
        assert_eq!(entry.one("objectguid"), One::Value(guid));
        assert_eq!(entry.one("MAIL"), One::Several);
        assert_eq!(entry.one("entryUUID"), One::Absent);
    }

    #[test]
    fn an_entry_that_cannot_be_read_is_none_and_no_panic() {
        let broken = [
            constructed(19, TagClass::Application, vec![primitive(b"ldap://elsewhere")]),
            StructureTag { class: TagClass::Application, id: 4, payload: PL::P(vec![1]) },
            constructed(4, TagClass::Application, vec![]),
            constructed(4, TagClass::Application, vec![primitive(b"\xff")]),
            entry_tag("dc=x", vec![primitive(b"not an attribute")]),
            entry_tag("dc=x", vec![constructed(16, TagClass::Universal, vec![primitive(b"a")])]),
            entry_tag(
                "dc=x",
                vec![constructed(
                    16,
                    TagClass::Universal,
                    vec![primitive(b"a"), primitive(b"values not a set")],
                )],
            ),
        ];
        for tag in broken {
            assert!(Entry::read(ResultEntry::new(tag.clone())).is_none(), "{tag:?}");
        }
    }
}
