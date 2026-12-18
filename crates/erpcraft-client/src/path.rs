// SPDX-License-Identifier: AGPL-3.0-only
//! The API's paths and query strings. A record's name goes in as one path segment,
//! percent-encoded, so a name with `/`, `?`, `#`, spaces or any other character reaches the
//! server whole. A record type's path is the plural the server routes by (`companies`).

use erpcraft_api::{ListQuery, record_type_path};

use crate::error::ClientError;

/// Where every route of version 1 starts.
const API_PREFIX: &str = "/api/v1";

/// Which record of a record type a call is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordRef<'a> {
    /// By its name: `/api/v1/<path>/<name>`.
    Name(&'a str),
    /// By its numeric id: `/api/v1/<path>/by-id/<id>`.
    Id(i64),
}

/// A route of the sign-in endpoints.
pub(crate) fn auth_path(route: &str) -> String {
    format!("{API_PREFIX}/auth/{route}")
}

/// The path of a record type's collection (list and create) or of its single record.
pub(crate) fn collection_path(record_type: &str) -> Result<String, ClientError> {
    check_record_type(record_type)?;
    Ok(format!("{API_PREFIX}/{record_type}"))
}

/// The path of one record.
pub(crate) fn record_path(record_type: &str, record: RecordRef<'_>) -> Result<String, ClientError> {
    let collection = collection_path(record_type)?;
    match record {
        RecordRef::Name(name) => Ok(format!("{collection}/{}", name_segment(name)?)),
        RecordRef::Id(id) => Ok(format!("{collection}/by-id/{id}")),
    }
}

/// The longest record type identifier (`erpcraft-meta`'s limit, Postgres's for a name).
const MAX_RECORD_TYPE_NAME: usize = 63;

/// The path of a record type's description, by the record type's identifier, as every record
/// type's name is: 1 to 63 bytes of lower case letters, digits and `_`, starting with a letter,
/// without `__`. It needs no encoding, and a name that is none is refused before anything is
/// sent.
pub(crate) fn record_type_description_path(name: &str) -> Result<String, ClientError> {
    // The length first, so a long input is neither scanned nor copied.
    if name.len() > MAX_RECORD_TYPE_NAME {
        return Err(ClientError::InvalidPath(String::new()));
    }
    let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    let starts_with_letter = name.bytes().next().is_some_and(|byte| byte.is_ascii_lowercase());
    if !starts_with_letter || !name.bytes().all(allowed) || name.contains("__") {
        return Err(ClientError::InvalidPath(name.to_owned()));
    }
    Ok(record_type_path(name))
}

/// A list's query string, with its leading `?`, or nothing when the query is empty. The
/// filters go as one `filters` parameter, their JSON array percent-encoded.
///
/// # Errors
/// [`ClientError::Convert`] if the filters can't be written as JSON (nothing is sent).
pub(crate) fn list_query(query: &ListQuery) -> Result<String, ClientError> {
    let mut pairs = Vec::new();
    if let Some(cursor) = &query.cursor {
        pairs.push(format!("cursor={}", encode(cursor)));
    }
    if let Some(limit) = query.limit {
        pairs.push(format!("limit={limit}"));
    }
    let filters = query
        .filters_param()
        .map_err(|source| ClientError::Convert { source, idempotency_key: None })?;
    if let Some(filters) = filters {
        pairs.push(format!("filters={}", encode(&filters)));
    }
    Ok(if pairs.is_empty() { String::new() } else { format!("?{}", pairs.join("&")) })
}

/// A record type's path: lower case letters, digits, `-` and `_`, as the server's routes are.
fn check_record_type(record_type: &str) -> Result<(), ClientError> {
    let allowed = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
    };
    if record_type.is_empty() || !record_type.bytes().all(allowed) {
        return Err(ClientError::InvalidPath(record_type.to_owned()));
    }
    Ok(())
}

/// A record name as one path segment. An empty name and the dot segments (`.` and `..`, which
/// URL parsers fold away even percent-encoded) cannot be sent by name; such a record is reached
/// by id.
fn name_segment(name: &str) -> Result<String, ClientError> {
    if matches!(name, "" | "." | "..") {
        return Err(ClientError::InvalidPath(name.to_owned()));
    }
    Ok(encode(name))
}

/// Percent-encodes every byte but RFC 3986's unreserved characters (`A-Z a-z 0-9 - . _ ~`).
pub(crate) fn encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    const NIBBLE_BITS: u32 = 4;
    const LOW_NIBBLE: u8 = 0x0F;
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let high_nibble = usize::from(byte.wrapping_shr(NIBBLE_BITS));
            let high = HEX.get(high_nibble).copied().unwrap_or(b'0');
            let low = HEX.get(usize::from(byte & LOW_NIBBLE)).copied().unwrap_or(b'0');
            encoded.extend(['%', char::from(high), char::from(low)]);
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_segment_whatever_it_holds() {
        let path = record_path("companies", RecordRef::Name("A/B Co? #1 & ß")).unwrap();
        assert_eq!(path, "/api/v1/companies/A%2FB%20Co%3F%20%231%20%26%20%C3%9F");
        let plain = record_path("companies", RecordRef::Name("Test-Co_1.~")).unwrap();
        assert_eq!(plain, "/api/v1/companies/Test-Co_1.~");
    }

    #[test]
    fn a_record_by_id_is_under_by_id() {
        let path = record_path("currencies", RecordRef::Id(840)).unwrap();
        assert_eq!(path, "/api/v1/currencies/by-id/840");
    }

    #[test]
    fn names_and_paths_that_cannot_travel_are_refused() {
        for name in ["", ".", ".."] {
            let refused = record_path("companies", RecordRef::Name(name));
            assert!(matches!(refused, Err(ClientError::InvalidPath(_))), "{name:?}");
        }
        for record_type in ["", "Companies", "a/b", "../auth", "a b"] {
            let refused = collection_path(record_type);
            assert!(matches!(refused, Err(ClientError::InvalidPath(_))), "{record_type:?}");
        }
        assert_eq!(collection_path("tenant_settings").unwrap(), "/api/v1/tenant_settings");
    }

    #[test]
    fn a_record_types_description_is_named_by_its_identifier() {
        let path = record_type_description_path("tenant_settings").unwrap();
        assert_eq!(path, "/api/v1/meta/record-types/tenant_settings");
        let longest = "a".repeat(63);
        assert!(record_type_description_path(&longest).is_ok());
        let too_long = "a".repeat(64);
        let refused_names =
            ["", "Company", "tenant-settings", "a/b", "..", "a%2Fb", "1abc", "_abc", "a__b"];
        for name in refused_names.into_iter().chain([too_long.as_str()]) {
            let refused = record_type_description_path(name);
            assert!(matches!(refused, Err(ClientError::InvalidPath(_))), "{name:?}");
        }
    }

    #[test]
    fn a_list_query_carries_only_what_is_set() {
        assert_eq!(list_query(&ListQuery::default()).unwrap(), "");
        let query =
            ListQuery { cursor: Some("i4+/=".to_owned()), limit: Some(50), filters: Vec::new() };
        assert_eq!(list_query(&query).unwrap(), "?cursor=i4%2B%2F%3D&limit=50");
        assert_eq!(auth_path("sign-in"), "/api/v1/auth/sign-in");
    }

    #[test]
    fn a_list_querys_filters_go_as_one_encoded_json_array() {
        let open = vec![erpcraft_api::FieldFilter::eq("tax_id", "OPEN")];
        let query = ListQuery { cursor: Some("i9".to_owned()), ..ListQuery::filtered(open) };
        let array = "%5B%7B%22field%22%3A%22tax_id%22%2C%22op%22%3A%22eq%22%2C%22value%22%3A\
                     %22OPEN%22%7D%5D";
        assert_eq!(list_query(&query).unwrap(), format!("?cursor=i9&filters={array}"));
    }
}
