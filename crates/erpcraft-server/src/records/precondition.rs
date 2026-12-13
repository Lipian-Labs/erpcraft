// SPDX-License-Identifier: AGPL-3.0-only
//! The version a write expects (`If-Match`) and the version an answer carries (`ETag`), on the
//! record routes.
//!
//! `PUT`, `PATCH` and `DELETE` may carry `If-Match` with one strong entity tag, the `ETag` of
//! the record as the client read it (`erpcraft_api::RecordVersion`). The record store compares
//! it under the record's lock once the permission checks have passed (so a record the caller
//! may not read still answers 404) and before the body is checked, and refuses a stale one with
//! `PRECONDITION_FAILED` (412), changing nothing. A header that is there but is not exactly one
//! strong tag (a weak tag, a list, `*`, two headers, anything malformed or longer than
//! `erpcraft_api::MAX_VERSION_LENGTH`) is refused as a bad request before anything runs: the
//! client meant to guard its write, and a guard the server cannot read must not be dropped.
//! Without the header nothing is compared, as before.
//!
//! `If-Match` is not part of the idempotency key's request hash, which covers the method, the
//! path and query, and the body only: a retry with the same key replays the first answer
//! (whose `ETag` is stored with it), whatever it sends in `If-Match`.

use axum::http::HeaderMap;
use erpcraft_api::{IF_MATCH_HEADER, RecordVersion};

use crate::respond::ServerError;

/// The text of an `If-Match` the server cannot read.
const NOT_ONE_TAG: &str = "If-Match must hold exactly one strong entity tag: the ETag of the \
     record as you read it, in double quotes.";

/// The version `headers` say the write expects; `None` when there is no `If-Match`.
///
/// # Errors
/// [`ServerError::BadRequest`] when `If-Match` is there but is not one strong entity tag.
pub(crate) fn expected_version(headers: &HeaderMap) -> Result<Option<RecordVersion>, ServerError> {
    let mut values = headers.get_all(IF_MATCH_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ServerError::BadRequest(NOT_ONE_TAG));
    }
    value
        .to_str()
        .ok()
        .and_then(RecordVersion::from_entity_tag)
        .map(Some)
        .ok_or(ServerError::BadRequest(NOT_ONE_TAG))
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn with(values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(IF_MATCH_HEADER, HeaderValue::from_str(value).unwrap());
        }
        headers
    }

    #[test]
    fn no_if_match_expects_nothing() {
        assert_eq!(expected_version(&HeaderMap::new()).unwrap(), None);
    }

    #[test]
    fn one_strong_tag_is_the_expected_version() {
        let expected = RecordVersion::new("1765612345678901");
        assert_eq!(expected_version(&with(&["\"1765612345678901\""])).unwrap(), expected);
    }

    #[test]
    fn anything_but_one_strong_tag_is_a_bad_request() {
        // 65 characters: one more than a version may have.
        let long = format!("\"{}\"", "7".repeat(65));
        let refused: [&[&str]; 7] = [
            &["*"],
            &["W/\"7\""],
            &["\"7\", \"8\""],
            &["7"],
            &["\"\""],
            &[long.as_str()],
            &["\"7\"", "\"7\""],
        ];
        for values in refused {
            let read = expected_version(&with(values));
            assert!(matches!(read, Err(ServerError::BadRequest(_))), "{values:?}");
        }
    }

    #[test]
    fn a_value_that_is_not_text_is_a_bad_request() {
        let mut headers = HeaderMap::new();
        headers.insert(IF_MATCH_HEADER, HeaderValue::from_bytes(b"\"\xff\"").unwrap());
        assert!(matches!(expected_version(&headers), Err(ServerError::BadRequest(_))));
    }
}
