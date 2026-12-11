// SPDX-License-Identifier: AGPL-3.0-only
//! [`RequestId`]: the id every response carries, in `x-request-id` and in `meta.request_id`.
//! A client's own id is kept when it is visible ASCII of at most `MAX_KEY_LENGTH` bytes, so the
//! client can find its request in the server's log; otherwise the server makes one.

use std::convert::Infallible;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{Extensions, HeaderMap};
use erpcraft_api::{MAX_KEY_LENGTH, REQUEST_ID_HEADER};

/// Random bytes in a request id the server makes (32 hexadecimal digits).
const REQUEST_ID_BYTES: usize = 16;

/// Counts ids made without the random source, so even those differ within a process.
static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A request's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequestId(String);

impl RequestId {
    /// The client's id from `headers` if it is acceptable, otherwise a fresh one.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        headers
            .get(REQUEST_ID_HEADER)
            .and_then(|value| value.to_str().ok())
            .filter(|text| is_visible_key(text))
            .map_or_else(Self::fresh, |text| Self(text.to_owned()))
    }

    /// A new id: 16 random bytes in hexadecimal, or, if the random source fails, the process
    /// id, the time and a counter.
    pub(crate) fn fresh() -> Self {
        let mut bytes = [0_u8; REQUEST_ID_BYTES];
        match getrandom::fill(&mut bytes) {
            Ok(()) => Self(hex::encode(bytes)),
            Err(error) => {
                tracing::warn!(error = %error, "no randomness; request id from a counter");
                let count = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_nanos());
                Self(format!("{:x}-{nanos:x}-{count:x}", process::id()))
            }
        }
    }

    /// The id the edge layer gave the request, from its extensions (a fresh one if it has
    /// none, which only a request that skipped the edge layer could lack).
    pub(crate) fn of(extensions: &Extensions) -> Self {
        extensions.get::<Self>().cloned().unwrap_or_else(Self::fresh)
    }

    /// The id's text.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl<S: Send + Sync> FromRequestParts<S> for RequestId {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::of(&parts.extensions))
    }
}

/// `true` if `text` is 1 to `MAX_KEY_LENGTH` bytes of visible ASCII (`!` to `~`): the rule for
/// request ids and idempotency keys alike.
pub(crate) fn is_visible_key(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_KEY_LENGTH
        && text.bytes().all(|byte| byte.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn visible_keys_are_one_to_128_printable_ascii_bytes_without_spaces() {
        assert!(is_visible_key("a"));
        assert!(is_visible_key("order-42/retry_1~!"));
        assert!(is_visible_key(&"k".repeat(128)));
        assert!(!is_visible_key(""));
        assert!(!is_visible_key(&"k".repeat(129)));
        assert!(!is_visible_key("has space"));
        assert!(!is_visible_key("tab\there"));
        assert!(!is_visible_key("café"));
    }

    #[test]
    fn a_good_client_id_is_kept_and_a_bad_one_replaced() {
        let mut headers = HeaderMap::new();
        headers.insert(REQUEST_ID_HEADER, HeaderValue::from_static("client-7"));
        assert_eq!(RequestId::from_headers(&headers).as_str(), "client-7");
        headers.insert(REQUEST_ID_HEADER, HeaderValue::from_static("two words"));
        let replaced = RequestId::from_headers(&headers);
        assert_eq!(replaced.as_str().len(), 32);
        assert!(replaced.as_str().bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn fresh_ids_differ() {
        assert_ne!(RequestId::fresh(), RequestId::fresh());
    }
}
