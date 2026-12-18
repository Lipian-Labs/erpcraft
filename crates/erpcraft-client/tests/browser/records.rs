// SPDX-License-Identifier: AGPL-3.0-only
//! Record calls through `fetch` against the server on another origin: the version read from
//! `ETag` and sent back as `If-Match`, the replay header read after a write sent again under its
//! key, and the body limit on an answer whose length the server announces (`Content-Length`,
//! which a browser always shows a page, so it is refused before the body is read).

use erpcraft_api::{ErrorCode, ListQuery, Record};
use erpcraft_client::{Client, ClientError, IdempotencyKey, RecordRef};
use wasm_bindgen_test::wasm_bindgen_test;

use crate::settings::{company, signed_in, unique};

/// The record type the tests write.
const COMPANIES: &str = "companies";
/// A page as large as the server gives.
const PAGE: u32 = 100;
/// Pages read at most while looking for a record in a list.
const MAX_PAGES: usize = 50;
/// A body limit below any envelope the server writes.
const TINY_BODY_LIMIT: usize = 32;

/// The company's name in `body`.
fn name_of(body: &Record) -> String {
    body["company_name"].as_str().unwrap().to_owned()
}

/// Whether the list of companies holds one named `name`, reading page after page.
async fn listed(client: &Client, name: &str) -> bool {
    let mut query = ListQuery { limit: Some(PAGE), ..ListQuery::default() };
    for _ in 0..MAX_PAGES {
        let page = client.list(COMPANIES, &query).await.unwrap();
        if page.records.iter().any(|record| record["company_name"] == name) {
            return true;
        }
        match page.cursor {
            Some(cursor) => query.cursor = Some(cursor),
            None => return false,
        }
    }
    false
}

#[wasm_bindgen_test]
async fn a_record_is_created_read_listed_and_deleted() {
    let (client, _session) = signed_in().await;
    let body = company(&unique());
    let name = name_of(&body);
    let created = client.create(COMPANIES, &body).await.unwrap();
    assert!(!created.replayed);
    assert!(created.version.is_some(), "the ETag of a write is readable across origins");
    let read = client.read_versioned(COMPANIES, RecordRef::Name(&name)).await.unwrap();
    assert_eq!(read.data["company_name"], name.as_str());
    assert_eq!(read.version, created.version);
    assert!(listed(&client, &name).await, "{name} is not in the list");
    let target = RecordRef::Name(&name).expecting(read.version.as_ref());
    client.delete(COMPANIES, target).await.unwrap();
    let gone = client.read(COMPANIES, RecordRef::Name(&name)).await.unwrap_err();
    assert_eq!(gone.code(), Some(ErrorCode::NotFound), "{gone:?}");
}

#[wasm_bindgen_test]
async fn a_write_sent_again_under_its_key_is_replayed() {
    let (client, _session) = signed_in().await;
    let body = company(&unique());
    let name = name_of(&body);
    let key = IdempotencyKey::random().unwrap();
    let keyed = client.with_idempotency_key(key.clone());
    let first = keyed.create(COMPANIES, &body).await.unwrap();
    let again = keyed.create(COMPANIES, &body).await.unwrap();
    assert!(!first.replayed);
    assert!(again.replayed, "idempotency-replayed is readable across origins");
    assert_eq!(again.data, first.data);
    assert_eq!(again.idempotency_key.as_ref(), Some(&key));
    client.delete(COMPANIES, RecordRef::Name(&name)).await.unwrap();
}

#[wasm_bindgen_test]
async fn an_answer_over_the_body_limit_is_refused() {
    let (client, _session) = signed_in().await;
    let small = client.clone().with_max_body(TINY_BODY_LIMIT);
    let refused = small.list(COMPANIES, &ListQuery::default()).await.unwrap_err();
    let too_large = matches!(
        refused,
        ClientError::BodyTooLarge { status: 200, limit: TINY_BODY_LIMIT, idempotency_key: None }
    );
    assert!(too_large, "{refused:?}");
    client.list(COMPANIES, &ListQuery::default()).await.unwrap();
}
