// SPDX-License-Identifier: AGPL-3.0-only
//! The CORS layer (`tower-http`'s), built only when [`CorsConfig`] lists origins: without it the
//! server sends no CORS header at all, and a browser keeps every answer from a page on another
//! origin.
//!
//! For a listed origin it allows exactly what erpcraft-client sends and reads, no more:
//! - the methods of the record routes ([`ALLOWED_METHODS`]);
//! - the request headers beyond the ones a browser always allows ([`ALLOWED_HEADERS`]): the
//!   bearer token, the JSON body's type, the version a write expects, the tenant, the write's
//!   idempotency key and a caller's own request id;
//! - the answer's headers a script may read ([`EXPOSED_HEADERS`]): the record's version, a
//!   created record's address, the request id, whether a write was replayed, the wait the
//!   server asks for, the rate-limit counters and a download's file name
//!   (`Content-Disposition`).
//!
//! No credentials mode: the client signs with a bearer token in `Authorization`, never a
//! cookie, so `Access-Control-Allow-Credentials` is never sent and a page cannot make the
//! browser send cookies here. The layer answers a preflight itself (`OPTIONS` with the allowed
//! methods and headers, and the origin only when it is listed), so a preflight never reaches the
//! gates, is never counted against a rate limit and needs no credentials. An origin not listed
//! still gets its request served, as any client without a browser would, without
//! `Access-Control-Allow-Origin` (the expose list and `Vary` are written on every answer, and
//! are of no use to a page without it): CORS only decides what a browser lets a page read,
//! never who may call the API.

use std::time::Duration;

use axum::http::{HeaderName, HeaderValue, Method};
use erpcraft_api::{
    ETAG_HEADER, IDEMPOTENCY_KEY_HEADER, IF_MATCH_HEADER, REQUEST_ID_HEADER, TENANT_HEADER,
};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::config::CorsConfig;
use crate::idempotency::REPLAYED_HEADER;
use crate::rate_limit::{LIMIT_HEADER, REMAINING_HEADER, RESET_HEADER};

/// How long a browser may keep a preflight's answer before asking again: ten minutes, under
/// Chrome's own cap of two hours, so a change of the origins reaches every page soon.
const PREFLIGHT_MAX_AGE: Duration = Duration::from_secs(600);

/// The methods a page may use: those of the record routes.
const ALLOWED_METHODS: [Method; 5] =
    [Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE];

/// The request headers a page may send beyond those a browser always allows (`accept` among
/// them).
const ALLOWED_HEADERS: [&str; 6] = [
    "authorization",
    "content-type",
    IF_MATCH_HEADER,
    TENANT_HEADER,
    IDEMPOTENCY_KEY_HEADER,
    REQUEST_ID_HEADER,
];

/// The answer's headers a page may read beyond those a browser always shows (`content-type` and
/// `content-length` among them).
const EXPOSED_HEADERS: [&str; 9] = [
    ETAG_HEADER,
    "location",
    REQUEST_ID_HEADER,
    REPLAYED_HEADER,
    "retry-after",
    LIMIT_HEADER,
    REMAINING_HEADER,
    RESET_HEADER,
    "content-disposition",
];

/// The CORS layer for `config`'s origins, or `None` when it lists none (CORS off).
pub(crate) fn cors_layer(config: &CorsConfig) -> Option<CorsLayer> {
    if !config.is_enabled() {
        return None;
    }
    // Every origin was checked at start, so each is a valid header value.
    let origins: Vec<HeaderValue> =
        config.origins().iter().filter_map(|origin| HeaderValue::from_str(origin).ok()).collect();
    let layer = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods(ALLOWED_METHODS)
        .allow_headers(header_names(&ALLOWED_HEADERS))
        .expose_headers(header_names(&EXPOSED_HEADERS))
        .max_age(PREFLIGHT_MAX_AGE);
    Some(layer)
}

/// `names` as header names; each is a lower-case constant, so none is dropped (a test checks).
fn header_names(names: &[&str]) -> Vec<HeaderName> {
    names.iter().filter_map(|name| HeaderName::from_bytes(name.as_bytes()).ok()).collect()
}

#[cfg(test)]
mod tests {
    use axum::http::header;

    use super::*;

    #[test]
    fn every_listed_header_is_a_valid_name() {
        assert_eq!(header_names(&ALLOWED_HEADERS).len(), ALLOWED_HEADERS.len());
        assert_eq!(header_names(&EXPOSED_HEADERS).len(), EXPOSED_HEADERS.len());
        // The standard names the lists spell out, kept in step with `http`'s own.
        let standard = [
            ("authorization", header::AUTHORIZATION),
            ("content-type", header::CONTENT_TYPE),
            ("location", header::LOCATION),
            ("retry-after", header::RETRY_AFTER),
            ("content-disposition", header::CONTENT_DISPOSITION),
        ];
        for (spelled, name) in standard {
            assert_eq!(spelled, name.as_str());
        }
    }

    #[test]
    fn no_layer_without_an_origin() {
        assert!(cors_layer(&CorsConfig::default()).is_none());
        let config = CorsConfig::new(["http://127.0.0.1:8000"]).unwrap();
        assert!(cors_layer(&config).is_some());
    }
}
