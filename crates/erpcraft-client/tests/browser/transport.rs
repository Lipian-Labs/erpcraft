// SPDX-License-Identifier: AGPL-3.0-only
//! The transport's browser paths, against the fixture, which answers what the server cannot be
//! made to answer on demand: the wait before a retry (a `setTimeout` future, split into steps no
//! timer refuses) as long as the `Retry-After` a `503` asks, readable only because it is exposed
//! across origins; the write's key sent again unchanged on the retry; and the body limit checked
//! on a body the browser had to read whole, since its length was never announced.

use std::time::Duration;

use erpcraft_api::Record;
use erpcraft_client::{ClientError, RecordRef, RetryPolicy};
use wasm_bindgen_test::wasm_bindgen_test;

use crate::settings::{fixture_client, now_millis};

/// The seconds of `Retry-After` the fixture's `503` asks for.
const RETRY_AFTER_MILLIS: u64 = 1_000;
/// The client's own backoff, far shorter than `Retry-After`, so a wait that long shows the
/// header was read.
const BACKOFF: Duration = Duration::from_millis(50);
/// The fixture's large body: 4,096 bytes of filler in an envelope, sent without its length.
const LARGE_BODY_FILLER: usize = 4_096;
/// A limit below the large body.
const SMALL_LIMIT: usize = 1_024;
/// A limit above it.
const LARGE_LIMIT: usize = 65_536;

/// One retry, waiting [`BACKOFF`] unless the server asks for longer (up to five seconds).
fn one_retry() -> RetryPolicy {
    RetryPolicy {
        max_retries: 1,
        base_delay: BACKOFF,
        max_delay: BACKOFF,
        max_retry_after: Duration::from_secs(5),
        max_elapsed: Duration::from_secs(60),
    }
}

#[wasm_bindgen_test]
async fn a_write_answered_503_is_retried_after_the_wait_asked_with_the_same_key() {
    let client = fixture_client().with_retry_policy(one_retry());
    let started = now_millis();
    // The fixture answers `503` the first time it sees a key and `200` the second: a retry
    // under another key would get a second `503` and end the call with it.
    let written = client.create("unavailable-once", &Record::new()).await.unwrap();
    let waited = now_millis().saturating_sub(started);
    assert!(waited >= RETRY_AFTER_MILLIS, "waited {waited} ms, Retry-After was not honoured");
    let key = written.idempotency_key.unwrap();
    assert_eq!(written.data["idempotency_key"], key.as_str());
    assert_eq!(written.data["tries"], 2);
}

#[wasm_bindgen_test]
async fn a_body_without_its_length_is_refused_once_read_whole() {
    let small = fixture_client().with_max_body(SMALL_LIMIT);
    let refused = small.read("large", RecordRef::Name("body")).await.unwrap_err();
    let too_large =
        matches!(refused, ClientError::BodyTooLarge { status: 200, limit: SMALL_LIMIT, .. });
    assert!(too_large, "{refused:?}");
    let large = fixture_client().with_max_body(LARGE_LIMIT);
    let read = large.read("large", RecordRef::Name("body")).await.unwrap();
    assert_eq!(read["filler"].as_str().map(str::len), Some(LARGE_BODY_FILLER));
}
