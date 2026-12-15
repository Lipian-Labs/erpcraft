// SPDX-License-Identifier: AGPL-3.0-only
//! The idempotency key a write carries, and the hash that tells one request from another under
//! the same key.
//!
//! Keys are stored by user, and an agent acts as its user. Were its keys stored as it wrote them,
//! an agent and a program of the user's own that picked the same key could get each other's
//! stored answers: a success for a write that was never made, when the two requests differ only
//! in the version they expect, which the request hash leaves out. So an agent's key is stored
//! under a name made from the agent key's id and the agent's words, with a prefix no other
//! caller's key may have.

use axum::http::HeaderMap;
use erpcraft_api::IDEMPOTENCY_KEY_HEADER;
use erpcraft_auth::AgentKeyId;
use sha2::{Digest, Sha256};

use crate::edge::is_visible_key;
use crate::respond::ServerError;

/// Bytes of a request hash (SHA-256).
pub(crate) const REQUEST_HASH_BYTES: usize = 32;

/// Separates the hashed parts; neither a method nor a path can contain it, so no two requests
/// frame to the same bytes.
const SEPARATOR: [u8; 1] = [0];

/// What the stored key of every agent's write starts with, and nobody else's.
const AGENT_PREFIX: &str = "erpcraft-agent:";

/// The text of a key that only the server may make.
const RESERVED_KEY: &str =
    "An idempotency key may not start with \"erpcraft-agent:\". Send another one.";

/// A write's idempotency key: 1 to 128 bytes of visible ASCII.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdempotencyKey(String);

impl IdempotencyKey {
    /// The key in `headers`, from a caller that is no agent.
    ///
    /// # Errors
    /// [`ServerError::IdempotencyKeyRequired`] if there is none, or it is not visible ASCII of
    /// an acceptable length; [`ServerError::BadRequest`] if it is one only an agent's can be.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Result<Self, ServerError> {
        let given = given_key(headers)?;
        if given.starts_with(AGENT_PREFIX) {
            return Err(ServerError::BadRequest(RESERVED_KEY));
        }
        Ok(Self(given.to_owned()))
    }

    /// The key in `headers`, made `agent`'s own if the write came through an agent key: the same
    /// for the same agent key and words, so a retry is recognised.
    ///
    /// # Errors
    /// As [`IdempotencyKey::from_headers`]; an agent may use any words.
    pub(crate) fn of_caller(
        headers: &HeaderMap,
        agent: Option<AgentKeyId>,
    ) -> Result<Self, ServerError> {
        let Some(agent) = agent else {
            return Self::from_headers(headers);
        };
        let words = hex::encode(Sha256::digest(given_key(headers)?.as_bytes()));
        Ok(Self(format!("{AGENT_PREFIX}{}:{words}", agent.0)))
    }

    /// The key's text.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// The key as `headers` have it.
fn given_key(headers: &HeaderMap) -> Result<&str, ServerError> {
    headers
        .get(IDEMPOTENCY_KEY_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|text| is_visible_key(text))
        .ok_or(ServerError::IdempotencyKeyRequired)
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

    /// The headers of a write with key `words`.
    fn with_key(words: &str) -> HeaderMap {
        let value = HeaderValue::from_str(words).unwrap();
        HeaderMap::from_iter([(axum::http::HeaderName::from_static(IDEMPOTENCY_KEY_HEADER), value)])
    }

    /// The key stored for `words` from agent key `agent`.
    fn stored(agent: i64, words: &str) -> String {
        let key = IdempotencyKey::of_caller(&with_key(words), Some(AgentKeyId(agent)));
        key.unwrap().as_str().to_owned()
    }

    #[test]
    fn an_agents_retry_keeps_its_key_and_no_two_agents_share_one() {
        assert_eq!(stored(7, "change-1"), stored(7, "change-1"));
        assert_ne!(stored(7, "change-1"), stored(8, "change-1"));
        assert_ne!(stored(7, "change-1"), stored(7, "change-2"));
        assert!(is_visible_key(&stored(i64::MAX, &"k".repeat(128))));
    }

    #[test]
    fn nobody_else_can_send_the_key_an_agents_write_is_stored_under() {
        let headers = with_key(&stored(7, "change-1"));
        for refused in
            [IdempotencyKey::from_headers(&headers), IdempotencyKey::of_caller(&headers, None)]
        {
            assert!(matches!(refused, Err(ServerError::BadRequest(RESERVED_KEY))));
        }
        let own = IdempotencyKey::of_caller(&with_key("change-1"), None).unwrap();
        assert_eq!(own.as_str(), "change-1");
    }
}
