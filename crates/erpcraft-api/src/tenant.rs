// SPDX-License-Identifier: AGPL-3.0-only
//! The tenant header: which tenant a request with a token speaks for, by the tenant's name.
//!
//! An HTTP header value holds visible ASCII only, and a tenant's name may be any text
//! (`Société Générale`, `東京`). So the header carries the name's UTF-8 bytes percent-encoded:
//! every byte outside RFC 3986's unreserved set (`A-Z a-z 0-9 - . _ ~`) is written `%XX` in
//! upper-case hex, `%` and space included. A name made only of unreserved characters reads the
//! same encoded (`Acme`); a space becomes `%20` (`Acme%20Ltd`).
//!
//! Decoding is strict: a `%` not followed by two hex digits, any byte that is neither unreserved
//! nor part of an escape, or bytes that are not UTF-8 make the value refused, never passed
//! through as it is. The name is not normalised (Unicode or otherwise): the server compares it
//! with the stored name byte for byte.

/// The header that names the caller's tenant, by its name percent-encoded with
/// [`encode_tenant_name`], on every request that carries a token (bearer requests, refresh and
/// sign-out): a token is only ever looked up within its tenant. Sign-in names the tenant in its
/// JSON body instead, as it is.
pub const TENANT_HEADER: &str = "x-tenant";

/// The byte that starts an escape.
const PERCENT: u8 = b'%';

/// The base of an escape's two digits.
const HEX_RADIX: u32 = 16;

/// Why a [`TENANT_HEADER`] value names no tenant: a `%` not followed by two hex digits, a byte
/// outside RFC 3986's unreserved set that is not escaped, or escapes that are not UTF-8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidTenantHeader;

impl std::fmt::Display for InvalidTenantHeader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the tenant header is not a percent-encoded UTF-8 name")
    }
}

impl std::error::Error for InvalidTenantHeader {}

/// `name` as [`TENANT_HEADER`] carries it: its UTF-8 bytes, each one outside RFC 3986's
/// unreserved set written `%XX` in upper-case hex. Always visible ASCII without spaces.
pub fn encode_tenant_name(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    for byte in name.bytes() {
        if is_unreserved(byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The tenant's name a [`TENANT_HEADER`] value carries.
///
/// # Errors
/// [`InvalidTenantHeader`] for a `%` not followed by two hex digits (either case), a byte that
/// is neither unreserved nor escaped, or escaped bytes that are not UTF-8.
pub fn decode_tenant_name(value: &str) -> Result<String, InvalidTenantHeader> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.bytes();
    while let Some(byte) = rest.next() {
        let decoded = if byte == PERCENT {
            escaped_byte(rest.next(), rest.next()).ok_or(InvalidTenantHeader)?
        } else if is_unreserved(byte) {
            byte
        } else {
            return Err(InvalidTenantHeader);
        };
        bytes.push(decoded);
    }
    String::from_utf8(bytes).map_err(|_| InvalidTenantHeader)
}

/// The byte an escape's two digits `high` and `low` name; `None` unless both are hex digits.
fn escaped_byte(high: Option<u8>, low: Option<u8>) -> Option<u8> {
    let digits = [high?, low?];
    if !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let text = std::str::from_utf8(&digits).ok()?;
    u8::from_str_radix(text, HEX_RADIX).ok()
}

/// RFC 3986's unreserved characters: ASCII letters, digits, `-`, `.`, `_` and `~`.
fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The longest tenant name, in characters (`tenants.name` is `VARCHAR(140)`).
    const MAX_TENANT_NAME_CHARS: usize = 140;

    fn round_trip(name: &str) -> String {
        let encoded = encode_tenant_name(name);
        assert!(encoded.bytes().all(|byte| byte.is_ascii_graphic()), "{encoded}");
        assert_eq!(decode_tenant_name(&encoded).as_deref(), Ok(name), "{encoded}");
        encoded
    }

    #[test]
    fn names_beyond_ascii_round_trip_as_upper_case_escapes_of_their_utf_8() {
        // "é" is C3 A9 in UTF-8, a space 20; "東" is E6 9D B1 and "京" E4 BA AC.
        assert_eq!(round_trip("Société Générale"), "Soci%C3%A9t%C3%A9%20G%C3%A9n%C3%A9rale");
        assert_eq!(round_trip("東京"), "%E6%9D%B1%E4%BA%AC");
    }

    #[test]
    fn reserved_characters_percent_and_space_are_escaped() {
        assert_eq!(round_trip("50% + 1/2"), "50%25%20%2B%201%2F2");
        assert_eq!(round_trip("Acme\u{a0}Ltd"), "Acme%C2%A0Ltd");
    }

    #[test]
    fn a_name_of_unreserved_characters_reads_the_same_encoded() {
        assert_eq!(round_trip("Acme-Ltd_2.0~x"), "Acme-Ltd_2.0~x");
        assert_eq!(round_trip(""), "");
    }

    #[test]
    fn the_longest_name_of_four_byte_characters_round_trips() {
        // U+1F600 is four bytes in UTF-8, each written as an escape of three characters.
        let name = "\u{1F600}".repeat(MAX_TENANT_NAME_CHARS);
        assert_eq!(name.len(), 560);
        let encoded = round_trip(&name);
        assert_eq!(encoded.len(), 1680);
    }

    #[test]
    fn lower_case_escapes_are_read_too() {
        assert_eq!(decode_tenant_name("Soci%c3%a9t%c3%a9").as_deref(), Ok("Société"));
    }

    #[test]
    fn a_percent_without_two_hex_digits_is_refused() {
        for value in ["%", "%4", "a%2", "%G1", "%4G", "%+1", "%-1", "100%"] {
            assert_eq!(decode_tenant_name(value), Err(InvalidTenantHeader), "{value}");
        }
    }

    #[test]
    fn a_byte_that_should_have_been_escaped_is_refused() {
        for value in ["Acme Ltd", "a+b", "a/b", "Société", "a%20b c"] {
            assert_eq!(decode_tenant_name(value), Err(InvalidTenantHeader), "{value}");
        }
    }

    #[test]
    fn escapes_that_are_not_utf_8_are_refused() {
        // FF is never UTF-8; C3 alone starts a character it does not finish; C3 28 is not a
        // continuation.
        for value in ["%FF", "Soci%C3", "%C3%28", "%ED%A0%80"] {
            assert_eq!(decode_tenant_name(value), Err(InvalidTenantHeader), "{value}");
        }
    }
}
