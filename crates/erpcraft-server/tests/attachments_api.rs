// SPDX-License-Identifier: AGPL-3.0-only
//! The attachment routes end to end against a real Postgres, with the content in an in-memory
//! store the test shares with the app: an upload listed, read and downloaded back (bytes and
//! headers), refused files (a kind not allowed, a bad name, a body over the limit), refusals
//! (no right on the record reads as missing; a reader may download but not upload or delete),
//! a delete, a replayed upload, the sweep after a record's or a file's delete (and content two
//! files share surviving one's delete), and every route answering 503 without a store. Built
//! only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]
#![allow(clippy::unwrap_used, reason = "test helpers outside #[test] functions may panic")]

mod common;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use erpcraft_api::IDEMPOTENCY_KEY_HEADER;
use erpcraft_auth::TenantId;
use erpcraft_files::{ContentKey, ContentStore, ObjectContentStore, Sha256Digest};
use erpcraft_server::{Config, FilesConfig, REPLAYED_HEADER, TENANT_HEADER};
use serde_json::{Value, json};
use tower::ServiceExt;

use common::{COMPANY, Fixture, TENANT, US, User, tenant_header};

/// The seeded company, by name.
const TEST_CO: &str = "/api/v1/companies/Test%20Co";
/// A company that does not exist.
const NO_SUCH_CO: &str = "/api/v1/companies/No%20Such%20Co";
/// A plain text file's content.
const TEXT: &[u8] = b"Bracket drawing, revision B.\n";
/// `TEXT`'s SHA-256, worked out outside the code under test (`sha256sum`).
const TEXT_SHA256: &str = "d457ac47906415969bc50cbcaf57f0abeb87b935a77148135dc1c9859168ccda";
/// The media type a `.txt` file is stored and sent with.
const TEXT_PLAIN: &str = "text/plain";
/// What the server must send as the text file's `Content-Disposition` (RFC 6266, RFC 8187).
const NOTES_DISPOSITION: &str = "attachment; filename=\"notes.txt\"; filename*=UTF-8''notes.txt";
const SYSTEM_MANAGER: &str = "System Manager";
/// Reads companies, writes none (as in `records_api.rs`).
const ACCOUNTS_USER: &str = "Accounts User";

/// A response with its body as bytes, for downloads.
struct Raw {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Raw {
    fn header(&self, name: header::HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

/// The app with an in-memory store and sweeping switched on (`ERPCRAFT_FILES_SWEEP=on`), and the
/// store.
async fn with_store(mut config: Config) -> (Fixture, ObjectContentStore) {
    config.files.sweep = true;
    with_store_as(config).await
}

/// The app with an in-memory store and `config` as it is, and the store.
async fn with_store_as(config: Config) -> (Fixture, ObjectContentStore) {
    let store = ObjectContentStore::in_memory();
    (Fixture::with_content_store(config, store.clone()).await, store)
}

async fn manager(fixture: &Fixture) -> User {
    fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await
}

/// An upload request: `content` as the body of `POST <record>/attachments?file_name=<query>`,
/// `query` already percent-encoded, as `user` with idempotency key `key`.
fn upload_request(
    user: &User,
    (record, query): (&str, &str),
    (content, key): (&[u8], &str),
) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(format!("{record}/attachments?file_name={query}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", user.api_key))
        .header(TENANT_HEADER, tenant_header())
        .header(IDEMPOTENCY_KEY_HEADER, key)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(content.to_vec()))
        .unwrap()
}

/// Sends [`upload_request`] through the app.
async fn upload(
    fixture: &Fixture,
    (user, record, query): (&User, &str, &str),
    (content, key): (&[u8], &str),
) -> common::Reply {
    fixture.send(upload_request(user, (record, query), (content, key))).await
}

/// The attachments path of `record`.
fn attachments_of(record: &str) -> String {
    format!("{record}/attachments")
}

/// `GET uri` as `user`, the body kept as bytes.
async fn get_raw(fixture: &Fixture, user: &User, uri: &str) -> Raw {
    let request = common::request(Some(user), (Method::GET, uri), (None, None));
    let response = fixture.router.clone().oneshot(request).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Raw { status, headers, body }
}

/// The `Location` of a created file.
fn location(reply: &common::Reply) -> String {
    reply.header(header::LOCATION.as_str()).unwrap().to_owned()
}

/// Where the store keeps `TEXT` for the seeded tenant.
fn text_key() -> ContentKey {
    ContentKey::new(TenantId(TENANT), Sha256Digest::parse(TEXT_SHA256).unwrap())
}

/// Waits until the sweeps the app handed off after deletes have ended: they run on tasks of
/// their own, which the responses do not wait for.
async fn swept(fixture: &Fixture) {
    fixture.state.attachment_sweeps_settled().await;
}

/// The error's status, code and message, for comparing two answers.
fn shown(reply: &common::Reply) -> (StatusCode, Value, Value) {
    (reply.status, reply.body["error"]["code"].clone(), reply.body["error"]["message"].clone())
}

async fn queued(fixture: &Fixture) -> i64 {
    fixture.db.count("attachment_sweep_queue").await
}

#[tokio::test]
async fn an_upload_answers_201_with_its_location_and_is_listed() {
    let (fixture, store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let created = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "up-1")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let data = &created.body["data"];
    let id = data["id"].as_i64().unwrap();
    assert_eq!(location(&created), format!("/api/v1/files/{id}"));
    assert_eq!(data["file_name"], json!("notes.txt"));
    assert_eq!(data["size"], json!(TEXT.len()));
    assert_eq!(data["content_type"], json!(TEXT_PLAIN));
    assert_eq!(data["sha256"], json!(TEXT_SHA256));
    assert_eq!(data["record_type"], json!("company"));
    assert_eq!(data["record_id"], json!(COMPANY));
    assert!(store.exists(&text_key()).await.unwrap());
    let by_id = attachments_of(&format!("/api/v1/companies/by-id/{COMPANY}"));
    let listed = fixture.call(&user, (Method::GET, &by_id), None).await;
    assert_eq!(listed.status, StatusCode::OK, "{listed:?}");
    assert_eq!(listed.body["data"], json!([data.clone()]));
    let by_name = fixture.call(&user, (Method::GET, &attachments_of(TEST_CO)), None).await;
    assert_eq!(by_name.body["data"], listed.body["data"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_file_reads_back_as_metadata_and_downloads_with_its_headers() {
    let (fixture, _store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let created = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "up-1")).await;
    let file = location(&created);
    let read = fixture.call(&user, (Method::GET, &file), None).await;
    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    assert_eq!(read.body["data"], created.body["data"]);
    let download = get_raw(&fixture, &user, &format!("{file}/content")).await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.body.as_ref(), TEXT);
    assert_eq!(download.header(header::CONTENT_TYPE), Some(TEXT_PLAIN));
    let length = TEXT.len().to_string();
    assert_eq!(download.header(header::CONTENT_LENGTH), Some(length.as_str()));
    assert_eq!(download.header(header::CONTENT_DISPOSITION), Some(NOTES_DISPOSITION));
    assert_eq!(download.header(header::X_CONTENT_TYPE_OPTIONS), Some("nosniff"));
    fixture.finish().await;
}

#[tokio::test]
async fn a_kind_not_allowed_and_a_bad_name_are_refused_with_the_field_at_fault() {
    let (fixture, store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    let kind = upload(&fixture, (&user, TEST_CO, "drawing.svg"), (svg, "svg")).await;
    let path = upload(&fixture, (&user, TEST_CO, "..%2Fnotes.txt"), (TEXT, "path")).await;
    for refused in [&kind, &path] {
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY, "{refused:?}");
        assert_eq!(refused.code(), Some("VALIDATION_FAILED"));
        assert_eq!(refused.body["error"]["details"][0]["field"], json!("file_name"));
    }
    assert_eq!(fixture.db.count("attachment").await, 0);
    assert!(!store.exists(&text_key()).await.unwrap());
    fixture.finish().await;
}

#[tokio::test]
async fn a_body_over_the_upload_limit_is_413_and_one_at_the_limit_passes() {
    let limit: usize = 16;
    let max_upload_size = u64::try_from(limit).unwrap();
    let files = FilesConfig { max_upload_size, ..FilesConfig::default() };
    let (fixture, _store) = with_store(Config { files, ..Config::default() }).await;
    let user = manager(&fixture).await;
    let at_limit = vec![b'a'; limit];
    let over = vec![b'a'; limit.saturating_add(1)];
    let large = upload(&fixture, (&user, TEST_CO, "large.txt"), (&over, "large")).await;
    assert_eq!(large.status, StatusCode::PAYLOAD_TOO_LARGE, "{large:?}");
    assert_eq!(large.code(), Some("PAYLOAD_TOO_LARGE"));
    let fits = upload(&fixture, (&user, TEST_CO, "fits.txt"), (&at_limit, "fits")).await;
    assert_eq!(fits.status, StatusCode::CREATED, "{fits:?}");
    assert_eq!(fixture.db.count("attachment").await, 1);
    fixture.finish().await;
}

#[tokio::test]
async fn an_upload_without_any_right_on_the_record_reads_as_a_missing_record() {
    let (fixture, _store) = with_store(Config::default()).await;
    let nobody = fixture.user("nobody@example.com", &[]).await;
    let missing = upload(&fixture, (&nobody, NO_SUCH_CO, "notes.txt"), (TEXT, "m")).await;
    assert_eq!((missing.status, missing.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
    let by_id = format!("/api/v1/companies/by-id/{COMPANY}");
    for (step, record) in [TEST_CO, by_id.as_str()].into_iter().enumerate() {
        let key = format!("hidden-{step}");
        let hidden = upload(&fixture, (&nobody, record, "notes.txt"), (TEXT, &key)).await;
        assert_eq!(shown(&hidden), shown(&missing), "{record}: {hidden:?}");
        let list = fixture.call(&nobody, (Method::GET, &attachments_of(record)), None).await;
        assert_eq!(shown(&list), shown(&missing), "{record}: {list:?}");
    }
    assert_eq!(fixture.db.count("attachment").await, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn a_reader_may_download_but_not_upload_or_delete() {
    let (fixture, _store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let reader = fixture.user("reader@example.com", &[ACCOUNTS_USER]).await;
    let created = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "up-1")).await;
    let file = location(&created);
    let download = get_raw(&fixture, &reader, &format!("{file}/content")).await;
    assert_eq!((download.status, download.body.as_ref()), (StatusCode::OK, TEXT));
    let refused = upload(&fixture, (&reader, TEST_CO, "more.txt"), (TEXT, "r-up")).await;
    assert_eq!((refused.status, refused.code()), (StatusCode::FORBIDDEN, Some("FORBIDDEN")));
    let delete = fixture.write(&reader, (Method::DELETE, &file), (None, "r-del")).await;
    assert_eq!((delete.status, delete.code()), (StatusCode::FORBIDDEN, Some("FORBIDDEN")));
    assert_eq!(fixture.db.count("attachment").await, 1);
    fixture.finish().await;
}

#[tokio::test]
async fn a_deleted_file_is_gone_and_the_generic_route_still_refuses_deletes() {
    let (fixture, store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let created = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "up-1")).await;
    let file = location(&created);
    let id = created.body["data"]["id"].as_i64().unwrap();
    let generic = format!("/api/v1/attachments/by-id/{id}");
    let refused = fixture.write(&user, (Method::DELETE, &generic), (None, "generic")).await;
    assert_eq!(refused.status, StatusCode::METHOD_NOT_ALLOWED, "{refused:?}");
    let deleted = fixture.write(&user, (Method::DELETE, &file), (None, "del-1")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    swept(&fixture).await;
    let read = fixture.call(&user, (Method::GET, &file), None).await;
    assert_eq!((read.status, read.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
    let content = fixture.call(&user, (Method::GET, &format!("{file}/content")), None).await;
    assert_eq!(content.status, StatusCode::NOT_FOUND);
    assert_eq!(queued(&fixture).await, 0);
    assert!(!store.exists(&text_key()).await.unwrap());
    fixture.finish().await;
}

#[tokio::test]
async fn a_replayed_upload_stores_one_row_and_answers_the_same() {
    let (fixture, _store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let first = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "same-key")).await;
    let again = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "same-key")).await;
    assert_eq!(first.status, StatusCode::CREATED, "{first:?}");
    assert_eq!(again.status, StatusCode::CREATED, "{again:?}");
    assert_eq!(again.header(REPLAYED_HEADER), Some("true"));
    assert_eq!(again.body["data"], first.body["data"]);
    assert_eq!(location(&again), location(&first));
    assert_eq!(fixture.db.count("attachment").await, 1);
    let other_bytes: &[u8] = b"other bytes";
    let other = upload(&fixture, (&user, TEST_CO, "notes.txt"), (other_bytes, "same-key")).await;
    assert_eq!(other.code(), Some("IDEMPOTENCY_KEY_REUSED"), "{other:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn deleting_a_record_through_the_api_sweeps_its_attachments_content() {
    let (fixture, store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let body = json!({
        "company_name": "Sweep Co", "abbr": "SW", "country": US, "default_currency": "USD",
    });
    let companies = (Method::POST, "/api/v1/companies");
    let company = fixture.write(&user, companies, (Some(&body), "co")).await;
    assert_eq!(company.status, StatusCode::CREATED, "{company:?}");
    let record = "/api/v1/companies/Sweep%20Co";
    let created = upload(&fixture, (&user, record, "notes.txt"), (TEXT, "up-1")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    assert!(store.exists(&text_key()).await.unwrap());
    let deleted = fixture.write(&user, (Method::DELETE, record), (None, "del-co")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    swept(&fixture).await;
    assert_eq!(fixture.db.count("attachment").await, 0);
    assert_eq!(queued(&fixture).await, 0);
    assert!(!store.exists(&text_key()).await.unwrap());
    fixture.finish().await;
}

#[tokio::test]
async fn content_two_files_share_survives_the_delete_of_one() {
    let (fixture, store) = with_store(Config::default()).await;
    let user = manager(&fixture).await;
    let first = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "up-1")).await;
    let second = upload(&fixture, (&user, TEST_CO, "copy.txt"), (TEXT, "up-2")).await;
    assert_eq!(second.status, StatusCode::CREATED, "{second:?}");
    let first_file = location(&first);
    let deleted = fixture.write(&user, (Method::DELETE, &first_file), (None, "del-1")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    swept(&fixture).await;
    assert_eq!(queued(&fixture).await, 0);
    assert!(store.exists(&text_key()).await.unwrap());
    let download = get_raw(&fixture, &user, &format!("{}/content", location(&second))).await;
    assert_eq!((download.status, download.body.as_ref()), (StatusCode::OK, TEXT));
    fixture.finish().await;
}

#[tokio::test]
async fn with_sweeping_off_a_deleted_files_content_stays_stored_and_queued() {
    // The default configuration: sweeping off.
    let (fixture, store) = with_store_as(Config::default()).await;
    let user = manager(&fixture).await;
    let created = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "up-1")).await;
    let file = location(&created);
    let deleted = fixture.write(&user, (Method::DELETE, &file), (None, "del-1")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    fixture.state.run_cleanup_once().await.unwrap();
    swept(&fixture).await;
    let read = fixture.call(&user, (Method::GET, &file), None).await;
    assert_eq!((read.status, read.code()), (StatusCode::NOT_FOUND, Some("NOT_FOUND")));
    assert_eq!(fixture.db.count("attachment").await, 0);
    assert_eq!(queued(&fixture).await, 1);
    assert!(store.exists(&text_key()).await.unwrap());
    fixture.finish().await;
}

#[tokio::test]
async fn without_a_store_every_attachment_route_answers_503() {
    let fixture = Fixture::new().await;
    let user = manager(&fixture).await;
    let list = fixture.call(&user, (Method::GET, &attachments_of(TEST_CO)), None).await;
    let sent = upload(&fixture, (&user, TEST_CO, "notes.txt"), (TEXT, "up-1")).await;
    let read = fixture.call(&user, (Method::GET, "/api/v1/files/1"), None).await;
    let content = fixture.call(&user, (Method::GET, "/api/v1/files/1/content"), None).await;
    let delete = fixture.write(&user, (Method::DELETE, "/api/v1/files/1"), (None, "del")).await;
    for reply in [list, sent, read, content, delete] {
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "{reply:?}");
        assert_eq!(reply.code(), Some("ATTACHMENTS_NOT_CONFIGURED"));
        reply.assert_request_id_matches();
    }
    fixture.finish().await;
}
