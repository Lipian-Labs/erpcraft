// SPDX-License-Identifier: AGPL-3.0-only
//! The `Location` of a created record: its path by name, or by id when it has no name.

use erpcraft_records::Stored;
use serde_json::Value;

use super::table::RouteTarget;

/// The field every standalone record's name is in.
const NAME_FIELD: &str = "name";

/// The placeholder of the name in a by-name path template.
const NAME_PLACEHOLDER: &str = "{name}";

/// The placeholder of the id in a by-id path template.
const ID_PLACEHOLDER: &str = "{id}";

/// Where `stored` can be read: the by-name path with its name percent-encoded, or the by-id
/// path if the record carries no name or one that can't be a path segment; `None` if it has
/// neither.
pub(crate) fn location(target: &RouteTarget, stored: &Stored) -> Option<String> {
    let name = stored.record.get(NAME_FIELD).and_then(Value::as_str);
    if let Some(name) = name.filter(|name| is_segment(name)) {
        return Some(target.item_path.replace(NAME_PLACEHOLDER, &encode_segment(name)));
    }
    let id = stored.id?;
    let path = target.id_item_path.as_ref()?;
    Some(path.replace(ID_PLACEHOLDER, &id.to_string()))
}

/// Whether `name` survives as a path segment. `.` and `..` (even percent-encoded, RFC 3986
/// section 6.2.2.2) are dot segments that a client resolves away, and an empty segment names
/// the collection; such a record is located by id.
fn is_segment(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
}

/// `text` as one path segment: every byte but the unreserved ones (RFC 3986, section 2.3)
/// percent-encoded.
fn encode_segment(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push_str(&hex::encode_upper([byte]));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::records::table::RouteTable;

    fn located(name: &str) -> Option<String> {
        let table = RouteTable::build(&erpcraft_core::platform_schema().unwrap()).unwrap();
        let target = table.get("/api/v1/companies").unwrap();
        let record = json!({ "id": 7, "name": name }).as_object().unwrap().clone();
        let version = erpcraft_api::RecordVersion::new("1").unwrap();
        location(target, &Stored { id: Some(7), record, version })
    }

    #[test]
    fn a_record_is_located_by_name() {
        assert_eq!(located("Acme Ltd").as_deref(), Some("/api/v1/companies/Acme%20Ltd"));
        assert_eq!(located("...").as_deref(), Some("/api/v1/companies/..."));
    }

    #[test]
    fn a_name_that_is_a_dot_segment_or_empty_is_located_by_id() {
        for name in [".", "..", ""] {
            assert_eq!(located(name).as_deref(), Some("/api/v1/companies/by-id/7"), "{name:?}");
        }
    }

    #[test]
    fn unreserved_bytes_stay_and_the_rest_are_percent_encoded() {
        assert_eq!(encode_segment("Test-Co_1.0~"), "Test-Co_1.0~");
        assert_eq!(encode_segment("Acme Ltd/UK"), "Acme%20Ltd%2FUK");
        // "é" is C3 A9 in UTF-8.
        assert_eq!(encode_segment("Café"), "Caf%C3%A9");
    }
}
