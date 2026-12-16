// SPDX-License-Identifier: AGPL-3.0-only
//! The fake directory's BER, through `lber`: LDAP messages read and written, and search filters
//! matched against an entry and written back as text for the tests to look at.

use bytes::BytesMut;
use lber::common::TagClass;
use lber::structure::{PL, StructureTag};
use lber::structures::{ASNTag, Enumerated, Integer};

/// `SEQUENCE`, `SET`, `OCTET STRING`.
const SEQUENCE: u64 = 16;
const SET: u64 = 17;
const OCTET_STRING: u64 = 4;

/// One LDAP message: its id and its operation.
pub struct Message {
    pub id: i64,
    pub op: StructureTag,
    /// Each control's OID and value.
    pub controls: Vec<(Vec<u8>, Vec<u8>)>,
}

/// What reading the start of `buffer` gave.
pub enum Read {
    /// A message, and how many bytes it took.
    Message(Message, usize),
    /// Not all of it has come yet.
    Incomplete,
    /// Not an LDAP message.
    NotLdap,
}

/// The first message in `buffer`.
pub fn read(buffer: &[u8]) -> Read {
    match lber::parse::parse_tag(buffer) {
        Ok((rest, tag)) => {
            let used = buffer.len().saturating_sub(rest.len());
            match message(tag) {
                Some(message) => Read::Message(message, used),
                None => Read::NotLdap,
            }
        }
        Err(lber::Err::Incomplete(_)) => Read::Incomplete,
        Err(_) => Read::NotLdap,
    }
}

fn message(tag: StructureTag) -> Option<Message> {
    if tag.class != TagClass::Universal || tag.id != SEQUENCE {
        return None;
    }
    let mut parts = tag.expect_constructed()?.into_iter();
    let id = integer(parts.next()?)?;
    let op = parts.next()?;
    let controls = parts.next().and_then(StructureTag::expect_constructed).unwrap_or_default();
    let controls = controls.into_iter().filter_map(control).collect();
    (op.class == TagClass::Application).then_some(Message { id, op, controls })
}

/// One control: its OID first, its value last.
fn control(tag: StructureTag) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut parts = tag.expect_constructed()?;
    let value = bytes(parts.pop()?)?;
    Some((bytes(parts.into_iter().next()?)?, value))
}

/// A signed BER integer.
pub fn integer(tag: StructureTag) -> Option<i64> {
    let bytes = tag.expect_primitive()?;
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    let negative = bytes.first().is_some_and(|first| first & 0x80 != 0);
    let start: i64 = if negative { -1 } else { 0 };
    Some(bytes.iter().fold(start, |value, byte| value.wrapping_shl(8) | i64::from(*byte)))
}

/// The bytes of a primitive.
pub fn bytes(tag: StructureTag) -> Option<Vec<u8>> {
    tag.expect_primitive()
}

/// The message `id` carrying `op`, encoded.
pub fn encode(id: i64, op: StructureTag) -> BytesMut {
    let message = constructed(TagClass::Universal, SEQUENCE, vec![int(id), op]);
    let mut buffer = BytesMut::new();
    lber::write::encode_into(&mut buffer, message).expect("a message encodes");
    buffer
}

pub fn int(value: i64) -> StructureTag {
    Integer { inner: value, ..Default::default() }.into_structure()
}

pub fn enumerated(value: i64) -> StructureTag {
    Enumerated { inner: value, ..Default::default() }.into_structure()
}

pub fn octets(bytes: &[u8]) -> StructureTag {
    StructureTag { class: TagClass::Universal, id: OCTET_STRING, payload: PL::P(bytes.to_vec()) }
}

pub fn constructed(class: TagClass, id: u64, inner: Vec<StructureTag>) -> StructureTag {
    StructureTag { class, id, payload: PL::C(inner) }
}

/// An `LDAPResult` as the operation `op_id` (`BindResponse` 1, `SearchResultDone` 5,
/// `ExtendedResponse` 24) carries it.
pub fn result(op_id: u64, code: i64, text: &str) -> StructureTag {
    result_bytes(op_id, code, text.as_bytes())
}

/// As [`result`], with a text that need not be UTF-8, which LDAP says it is.
pub fn result_bytes(op_id: u64, code: i64, text: &[u8]) -> StructureTag {
    let parts = vec![enumerated(code), octets(b""), octets(text)];
    constructed(TagClass::Application, op_id, parts)
}

/// A `SearchResultEntry`.
pub fn entry(dn: &str, attributes: &[(String, Vec<Vec<u8>>)]) -> StructureTag {
    let attributes = attributes
        .iter()
        .map(|(name, values)| {
            let values = values.iter().map(|value| octets(value)).collect();
            constructed(
                TagClass::Universal,
                SEQUENCE,
                vec![octets(name.as_bytes()), constructed(TagClass::Universal, SET, values)],
            )
        })
        .collect();
    constructed(
        TagClass::Application,
        4,
        vec![octets(dn.as_bytes()), constructed(TagClass::Universal, SEQUENCE, attributes)],
    )
}

/// A `SearchResultReference` to `uri`.
pub fn reference(uri: &str) -> StructureTag {
    constructed(TagClass::Application, 19, vec![octets(uri.as_bytes())])
}

/// Whether `filter` matches an entry with `attributes`. Equality is without regard to ASCII case,
/// except for `objectGUID`, which is bytes. A substring filter matches nothing here: the client
/// never sends one.
pub fn matches(filter: &StructureTag, attributes: &[(String, Vec<Vec<u8>>)]) -> bool {
    let values = |name: &[u8]| -> Vec<&Vec<u8>> {
        attributes
            .iter()
            .filter(|(attribute, _)| attribute.as_bytes().eq_ignore_ascii_case(name))
            .flat_map(|(_, values)| values)
            .collect()
    };
    match (&filter.class, filter.id, &filter.payload) {
        (TagClass::Context, 0, PL::C(all)) => all.iter().all(|inner| matches(inner, attributes)),
        (TagClass::Context, 1, PL::C(any)) => any.iter().any(|inner| matches(inner, attributes)),
        (TagClass::Context, 2, PL::C(not)) => match not.as_slice() {
            [inner] => !matches(inner, attributes),
            _ => false,
        },
        (TagClass::Context, 3, PL::C(pair)) => match pair.as_slice() {
            [name, value] => {
                let (name, value) = (primitive(name), primitive(value));
                let is_binary = name.eq_ignore_ascii_case(b"objectGUID");
                values(name).iter().any(|candidate| {
                    if is_binary {
                        candidate.as_slice() == value
                    } else {
                        candidate.eq_ignore_ascii_case(value)
                    }
                })
            }
            _ => false,
        },
        (TagClass::Context, 7, PL::P(name)) => !values(name).is_empty(),
        _ => false,
    }
}

/// The filter as text, every value escaped as RFC 4515 does: a `*` in the text is a wildcard
/// the client sent, never a character of a value.
pub fn render(filter: &StructureTag) -> String {
    let list = |inner: &[StructureTag]| inner.iter().map(render).collect::<String>();
    match (&filter.class, filter.id, &filter.payload) {
        (TagClass::Context, 0, PL::C(all)) => format!("(&{})", list(all)),
        (TagClass::Context, 1, PL::C(any)) => format!("(|{})", list(any)),
        (TagClass::Context, 2, PL::C(not)) => format!("(!{})", list(not)),
        (TagClass::Context, 3, PL::C(pair)) => match pair.as_slice() {
            [name, value] => format!("({}={})", text(primitive(name)), escape(primitive(value))),
            _ => "(?)".to_owned(),
        },
        (TagClass::Context, 4, PL::C(parts)) => match parts.as_slice() {
            [name, ..] => format!("({}=<substrings>*)", text(primitive(name))),
            _ => "(?)".to_owned(),
        },
        (TagClass::Context, 7, PL::P(name)) => format!("({}=*)", text(name)),
        _ => "(?)".to_owned(),
    }
}

fn primitive(tag: &StructureTag) -> &[u8] {
    match &tag.payload {
        PL::P(bytes) => bytes,
        PL::C(_) => &[],
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// RFC 4515's escaping, and every byte that is not printable ASCII as `\xx` too.
pub fn escape(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| match byte {
            b'*' | b'(' | b')' | b'\\' => format!("\\{byte:02x}"),
            0x21..=0x7e | b' ' => char::from(*byte).to_string(),
            _ => format!("\\{byte:02x}"),
        })
        .collect()
}
