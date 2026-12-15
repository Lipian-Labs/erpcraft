// SPDX-License-Identifier: AGPL-3.0-only
//! The entry's stable id, as text and back. Pure: nothing here touches the network.
//!
//! Active Directory's `objectGUID` is 16 bytes, written as Microsoft writes a GUID: the first
//! three groups little-endian, the last two as they are (`{0x33221100, 0x5544, ...}`). The other
//! kinds keep their id as text already (`entryUUID`, `ipaUniqueID`, `nsUniqueId`).

use std::fmt::Write as _;

use crate::kind::DirectoryKind;

/// The longest id taken as text, in characters.
const MAX_TEXT_ID_CHARS: usize = 255;

/// The lengths of a GUID's groups, in bytes.
const GUID_GROUPS: [usize; 5] = [4, 2, 2, 2, 6];

/// The id as text, from the attribute's one value; `None` if it is not a usable id.
pub(crate) fn id_text(kind: DirectoryKind, value: &[u8]) -> Option<String> {
    match kind {
        DirectoryKind::ActiveDirectory => guid_text(value),
        DirectoryKind::OpenLdap | DirectoryKind::FreeIpa | DirectoryKind::Ds389 => {
            let text = std::str::from_utf8(value).ok()?;
            let usable = !text.trim().is_empty()
                && text.chars().count() <= MAX_TEXT_ID_CHARS
                && !text.chars().any(char::is_control);
            usable.then(|| text.to_owned())
        }
    }
}

/// The bytes to search for, from the id as [`id_text`] wrote it; `None` if no entry can have it.
pub(crate) fn id_bytes(kind: DirectoryKind, text: &str) -> Option<Vec<u8>> {
    match kind {
        DirectoryKind::ActiveDirectory => guid_bytes(text),
        DirectoryKind::OpenLdap | DirectoryKind::FreeIpa | DirectoryKind::Ds389 => {
            id_text(kind, text.as_bytes()).map(String::into_bytes)
        }
    }
}

/// `objectGUID`'s 16 bytes as Microsoft writes the GUID, in lower case.
fn guid_text(value: &[u8]) -> Option<String> {
    let bytes: &[u8; 16] = value.try_into().ok()?;
    let mut text = String::with_capacity(36);
    let mut rest = bytes.as_slice();
    for (number, length) in GUID_GROUPS.into_iter().enumerate() {
        let (group, after) = rest.split_at_checked(length)?;
        rest = after;
        if number > 0 {
            text.push('-');
        }
        let ordered: Vec<u8> =
            if number < 3 { group.iter().rev().copied().collect() } else { group.to_vec() };
        for byte in ordered {
            write!(text, "{byte:02x}").ok()?;
        }
    }
    Some(text)
}

/// A GUID as Microsoft writes it, in either case, back to `objectGUID`'s 16 bytes.
fn guid_bytes(text: &str) -> Option<Vec<u8>> {
    let groups: Vec<&str> = text.split('-').collect();
    if groups.len() != GUID_GROUPS.len() {
        return None;
    }
    let mut bytes = Vec::with_capacity(16);
    for (number, (group, length)) in groups.into_iter().zip(GUID_GROUPS).enumerate() {
        let mut decoded = hex(group)?;
        if decoded.len() != length {
            return None;
        }
        if number < 3 {
            decoded.reverse();
        }
        bytes.extend(decoded);
    }
    Some(bytes)
}

/// Hexadecimal digits, two to a byte.
fn hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AD: DirectoryKind = DirectoryKind::ActiveDirectory;

    /// A GUID as the bytes the directory sends and as the text Microsoft writes for them (worked
    /// out with Python's `uuid.UUID(bytes_le=...)`, which follows Microsoft's order).
    const GUID: [u8; 16] = [
        0x2b, 0x7c, 0x7c, 0x9c, 0x13, 0x76, 0x4d, 0x4c, 0xb5, 0x9b, 0xc7, 0x3a, 0xd5, 0x49, 0x6e,
        0x0e,
    ];
    const GUID_TEXT: &str = "9c7c7c2b-7613-4c4d-b59b-c73ad5496e0e";

    #[test]
    fn a_guid_is_written_as_microsoft_writes_it_and_read_back() {
        assert_eq!(id_text(AD, &GUID).as_deref(), Some(GUID_TEXT));
        assert_eq!(id_bytes(AD, GUID_TEXT), Some(GUID.to_vec()));
        assert_eq!(id_bytes(AD, &GUID_TEXT.to_uppercase()), Some(GUID.to_vec()));
    }

    #[test]
    fn what_is_not_a_guid_is_no_id() {
        assert_eq!(id_text(AD, &GUID[..15]), None);
        assert_eq!(id_text(AD, &[0; 17]), None);
        for text in [
            "",
            "9c7c7c2b76134c4db59bc73ad5496e0e",
            "9c7c7c2b-7613-4c4d-b59b-c73ad5496e0",
            "9c7c7c2b-7613-4c4d-b59b-c73ad5496e0e0",
            "9c7c7c2b-7613-4c4d-b59bc-73ad5496e0e",
            "9c7c7c2g-7613-4c4d-b59b-c73ad5496e0e",
            "{9c7c7c2b-7613-4c4d-b59b-c73ad5496e0e}",
            "9c7c7c2b-7613-4c4d-b59b-c73ad5496é",
        ] {
            assert_eq!(id_bytes(AD, text), None, "{text}");
        }
    }

    #[test]
    fn a_text_id_must_be_usable_text() {
        let kind = DirectoryKind::OpenLdap;
        let uuid = "5f6a1b2c-0d3e-4f50-8a9b-0c1d2e3f4a5b";
        assert_eq!(id_text(kind, uuid.as_bytes()).as_deref(), Some(uuid));
        assert_eq!(id_bytes(kind, uuid), Some(uuid.as_bytes().to_vec()));
        for value in [&b""[..], b"  ", b"a\nb", b"\xff\xfe", "x".repeat(256).as_bytes()] {
            assert_eq!(id_text(kind, value), None, "{value:?}");
        }
    }
}
