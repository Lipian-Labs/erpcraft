// SPDX-License-Identifier: AGPL-3.0-only
//! A stored record's version: the token a client hands back so a write is refused when the
//! record changed since it was read.
//!
//! The server sends a record's version in the `ETag` header of every answer that carries the
//! record (a read, a create, an update, a replace), as a strong entity tag: the token in double
//! quotes. A write (`PUT`, `PATCH`, `DELETE`) may carry it back in `If-Match`; the server then
//! makes the change only if the record still has that version, and answers
//! `412 PRECONDITION_FAILED` otherwise, changing nothing. A write without `If-Match` is not
//! checked, as before.
//!
//! The token is opaque: a client compares it for equality and sends it back, nothing else. It
//! changes on every stored change of the record, child rows included, and a record never has
//! the same version twice. It is the record's own stored state only: renaming a record it links
//! to changes the names a read shows, not the version. A write that must link to the records
//! read sends the read's link ids back ([`crate::LINKS_KEY`]).

use serde::{Deserialize, Serialize};

/// The header a write states the version it expects in (RFC 9110).
pub const IF_MATCH_HEADER: &str = "if-match";

/// The header an answer carries a record's version in (RFC 9110).
pub const ETAG_HEADER: &str = "etag";

/// The longest token a server sends or accepts, in bytes.
pub const MAX_VERSION_LENGTH: usize = 64;

/// A record's version, as the server gave it. Opaque: compare and send back. Read from JSON
/// only through [`RecordVersion::new`], so a token it refuses is refused there too.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct RecordVersion(String);

/// Why a string is not a [`RecordVersion`]: empty, longer than [`MAX_VERSION_LENGTH`], or with
/// characters other than ASCII letters, digits, `-`, `_` and `.`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidVersion;

impl std::fmt::Display for InvalidVersion {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a record version is 1 to 64 ASCII letters, digits, '-', '_' or '.'")
    }
}

impl std::error::Error for InvalidVersion {}

impl TryFrom<String> for RecordVersion {
    type Error = InvalidVersion;

    fn try_from(token: String) -> Result<Self, Self::Error> {
        Self::new(&token).ok_or(InvalidVersion)
    }
}

impl From<RecordVersion> for String {
    fn from(version: RecordVersion) -> Self {
        version.0
    }
}

impl RecordVersion {
    /// The version with token `token`: 1 to [`MAX_VERSION_LENGTH`] bytes of ASCII letters,
    /// digits, `-`, `_` and `.`, so it needs no escaping in a header. `None` for anything else.
    pub fn new(token: &str) -> Option<Self> {
        let allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.');
        let fits = !token.is_empty() && token.len() <= MAX_VERSION_LENGTH;
        (fits && token.bytes().all(allowed)).then(|| Self(token.to_owned()))
    }

    /// The version an `ETag` or `If-Match` value names: one strong entity tag (`"token"`).
    /// `None` for a weak tag, a list, `*` or anything that is not one quoted token.
    pub fn from_entity_tag(value: &str) -> Option<Self> {
        let token = value.trim().strip_prefix('"')?.strip_suffix('"')?;
        Self::new(token)
    }

    /// The token.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The version as a strong entity tag, for `ETag` and `If-Match`.
    pub fn to_entity_tag(&self) -> String {
        format!("\"{}\"", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_round_trips_through_its_entity_tag() {
        let version = RecordVersion::new("1765612345678901").unwrap();
        assert_eq!(version.to_entity_tag(), "\"1765612345678901\"");
        assert_eq!(RecordVersion::from_entity_tag("\"1765612345678901\""), Some(version.clone()));
        assert_eq!(RecordVersion::from_entity_tag(" \"1765612345678901\" "), Some(version));
    }

    #[test]
    fn only_one_strong_tag_of_plain_characters_is_a_version() {
        for value in ["", "\"\"", "*", "W/\"7\"", "\"7\", \"8\"", "7", "\"a b\"", "\"a\"b\""] {
            assert_eq!(RecordVersion::from_entity_tag(value), None, "{value}");
        }
        assert!(RecordVersion::new(&"7".repeat(64)).is_some());
        assert!(RecordVersion::new(&"7".repeat(65)).is_none());
    }

    #[test]
    fn a_version_is_written_as_its_token() {
        let version = RecordVersion::new("v1.a-b_c").unwrap();
        assert_eq!(serde_json::to_string(&version).unwrap(), "\"v1.a-b_c\"");
    }

    #[test]
    fn only_a_valid_token_reads_from_json() {
        let read: RecordVersion = serde_json::from_str("\"v1.a-b_c\"").unwrap();
        assert_eq!(read, RecordVersion::new("v1.a-b_c").unwrap());
        let oversized = format!("\"{}\"", "7".repeat(MAX_VERSION_LENGTH.saturating_add(1)));
        for refused in ["\"a b\"", "\"\"", oversized.as_str()] {
            let read = serde_json::from_str::<RecordVersion>(refused);
            assert!(read.is_err(), "{refused}");
        }
    }
}
