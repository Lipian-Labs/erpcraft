// SPDX-License-Identifier: AGPL-3.0-only
//! The idempotency key a write carries, and the hash that tells one request from another under
//! the same key.

use axum::http::HeaderMap;
use erpcraft_api::IDEMPOTENCY_KEY_HEADER;
use sha2::{Digest, Sha256};

use crate::edge::is_visible_key;
use crate::respond::ServerError;

/// Bytes of a request hash (SHA-256).
pub(crate) const REQUEST_HASH_BYTES: usize = 32;

/// Separates the hashed parts; neither a method nor a path can contain it, so no two requests
/// frame to the same bytes.
const SEPARATOR: [u8; 1] = [0];

/// A write's idempotency key: 1 to 128 bytes of visible ASCII.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdempotencyKey(String);

impl IdempotencyKey {
    /// The key in `headers`.
    ///
    /// # Errors
    /// [`ServerError::IdempotencyKeyRequired`] if there is none, or it is not visible ASCII of
    /// an acceptable length.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Result<Self, ServerError> {
        headers
            .get(IDEMPOTENCY_KEY_HEADER)
            .and_then(|value| value.to_str().ok())
            .filter(|text| is_visible_key(text))
            .map(|text| Self(text.to_owned()))
            .ok_or(ServerError::IdempotencyKeyRequired)
    }

    /// The key's text.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// What one request is, for comparing a retry with the request its key was first used for:
/// SHA-256 of the method, a zero byte, the path and query, a zero byte, and the body.
pub(crate) fn request_hash(method: &str, path: &str, body: &[u8]) -> [u8; REQUEST_HASH_BYTES] {
    let mut hasher = Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(SEPARATOR);
    hasher.update(path.as_bytes());
    hasher.update(SEPARATOR);
    hasher.update(body);
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn the_hash_is_sha256_of_the_framed_request() {
        let framed = b"POST\0/api/v1/companies\0{\"company_name\":\"Acme\"}";
        let expected: [u8; REQUEST_HASH_BYTES] = Sha256::digest(framed).into();
        let hash = request_hash("POST", "/api/v1/companies", br#"{"company_name":"Acme"}"#);
        assert_eq!(hash, expected);
    }

    #[test]
    fn method_path_and_body_each_change_the_hash_and_bytes_cannot_move_between_them() {
        let base = request_hash("PUT", "/a", b"b");
        assert_ne!(base, request_hash("PATCH", "/a", b"b"));
        assert_ne!(base, request_hash("PUT", "/A", b"b"));
        assert_ne!(base, request_hash("PUT", "/a", b"c"));
        assert_ne!(request_hash("PUT", "/ab", b""), request_hash("PUT", "/a", b"b"));
    }

    #[test]
    fn a_key_must_be_present_and_visible_ascii() {
        let mut headers = HeaderMap::new();
        assert!(matches!(
            IdempotencyKey::from_headers(&headers),
            Err(ServerError::IdempotencyKeyRequired)
        ));
        headers.insert(IDEMPOTENCY_KEY_HEADER, HeaderValue::from_static("with space"));
        assert!(IdempotencyKey::from_headers(&headers).is_err());
        headers.insert(IDEMPOTENCY_KEY_HEADER, HeaderValue::from_static("order-1"));
        assert_eq!(IdempotencyKey::from_headers(&headers).unwrap().as_str(), "order-1");
    }
}
